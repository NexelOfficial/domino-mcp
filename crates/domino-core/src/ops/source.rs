//! Source code tools: read, edit (with exact-match safety), compile and validate design
//! element source.

use serde::{Deserialize, Serialize};

use crate::database::Database;
use crate::design::compile::{self, CompileState, Diagnostic, LsCompileResult};
use crate::design::element::{self, DesignEntry, SignatureInfo};
use crate::design::snapshot::{Store, sha256_hex};
use crate::design::source::{self, Content, LineEnding, Storage, Unit};
use crate::design::DesignType;
use crate::dxl::{ExportFormat, Exporter, ImportMode, ImportOptions, Importer};
use crate::error::{DominoError, ErrorCode, Result};
use crate::note::Note;
use crate::{Access, Session};

use super::design::{open_full, reread, selector};

fn yes() -> bool {
    true
}

fn one() -> usize {
    1
}

/// Element types whose embedded code is read through Designer DXL.
pub(crate) fn uses_dxl(t: DesignType) -> bool {
    matches!(
        t,
        DesignType::Form
            | DesignType::Subform
            | DesignType::Page
            | DesignType::Frameset
            | DesignType::View
            | DesignType::Folder
            | DesignType::Navigator
            | DesignType::SharedColumn
            | DesignType::SharedField
            | DesignType::Outline
            | DesignType::SharedAction
            | DesignType::DatabaseScript
            | DesignType::Agent
    )
}

/// All source units of an element plus the Designer DXL they came from (when used).
pub(crate) fn units(s: &Session, _db: &Database, note: &Note, e: &DesignEntry) -> Result<(Vec<Unit>, Option<String>)> {
    let limit = s.config.max_content_bytes.max(16 << 20);
    let mut out = source::native_units(note, e, limit)?;
    let mut dxl = None;
    // Agents keep their main code natively; other code (e.g. query formulas) only shows in DXL.
    if uses_dxl(e.design_type) && (out.is_empty() || e.design_type != DesignType::Agent) {
        let text = Exporter::new(ExportFormat::Dxl, limit)?.export_note(note)?;
        let mut d = source::dxl_units(&text)?;
        out.append(&mut d);
        dxl = Some(text);
    }
    Ok((out, dxl))
}

fn pick<'a>(units: &'a [Unit], id: Option<&str>) -> Result<&'a Unit> {
    match id {
        Some(id) => units.iter().find(|u| u.id == id).ok_or_else(|| {
            DominoError::invalid(format!("source unit '{id}' not found")).with_details(serde_json::json!({ "units": units.iter().map(|u| &u.id).collect::<Vec<_>>() }))
        }),
        None => match units {
            [] => Err(DominoError::unsupported("this design element has no editable source")),
            [u] => Ok(u),
            _ => units.iter().find(|u| u.id == "source").ok_or_else(|| {
                DominoError::invalid("this element has several source units; choose one with `unit`")
                    .with_details(serde_json::json!({ "units": units.iter().map(|u| &u.id).collect::<Vec<_>>() }))
            }),
        },
    }
}

pub(crate) fn text_of(u: &Unit) -> Option<&str> {
    match &u.content {
        Content::Text(t) => Some(t),
        Content::Binary(_) => None,
    }
}

/// Restates module-relative LotusScript compiler lines in terms of the source units: the
/// compiler numbers lines within a whole script module (for forms, all events together), so
/// a unit's text is located in the note's script items and lines inside it are renumbered.
fn locate_ls(note: &Note, units: &[Unit], diags: &mut [Diagnostic]) {
    let ls: Vec<&Unit> = units.iter().filter(|u| u.language == "lotusscript").collect();
    if let [only] = ls.as_slice() {
        if !only.storage.is_dxl() {
            // Libraries and agents: the unit is the whole module.
            for d in diags.iter_mut() {
                d.location.get_or_insert_with(|| only.id.clone());
            }
            return;
        }
    }
    let mut names: Vec<String> = note.items().into_iter().map(|i| i.name).filter(|n| {
        let l = n.to_ascii_lowercase();
        l.contains("script") && !l.ends_with("_o")
    }).collect();
    names.dedup();
    let modules: Vec<String> = names.iter().filter_map(|n| note.get(n).and_then(|v| v.as_text("\n"))).map(|t| t.replace("\r\n", "\n")).collect();
    for d in diags.iter_mut() {
        let Some(line) = d.line else { continue };
        for u in ls.iter().filter(|u| u.storage.is_dxl()) {
            let Some(t) = text_of(u) else { continue };
            let t = t.replace("\r\n", "\n");
            let needle = t.trim_end_matches('\n');
            if needle.trim().is_empty() {
                continue;
            }
            let starts: Vec<u32> = modules.iter().flat_map(|m| m.match_indices(needle).map(|(p, _)| m[..p].matches('\n').count() as u32 + 1).collect::<Vec<_>>()).collect();
            if let [start] = starts.as_slice() {
                let n = needle.split('\n').count() as u32;
                if line >= *start && line < start + n {
                    d.module_line = Some(line);
                    d.line = Some(line - start + 1);
                    d.location = Some(u.id.clone());
                    break;
                }
            }
        }
    }
}

/// Why compilation does not apply, or that it is unsupported, for a unit language.
fn compile_kind(lang: &str, t: DesignType) -> CompileState {
    match lang {
        "lotusscript" => CompileState::Compiled,
        "formula" => CompileState::Compiled,
        "xsp" if matches!(t, DesignType::Xpage | DesignType::CustomControl) => CompileState::Unsupported,
        "java" => CompileState::Unsupported,
        _ => CompileState::NotApplicable,
    }
}

// ---------------------------------------------------------------------------------------------
// design_get_source
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GetSourceArgs {
    pub database_path: String,
    pub design_type: Option<DesignType>,
    pub name: Option<String>,
    pub unid: Option<String>,
    pub note_id: Option<String>,
    /// Return only this unit (ids are listed when omitted).
    pub unit: Option<String>,
    /// Only units in this language (lotusscript, formula, javascript, server_javascript, xsp,
    /// css, xml, ...).
    pub language: Option<String>,
    /// Numbered excerpt from this line (1-based; requires a single unit).
    pub start_line: Option<usize>,
    pub end_line: Option<usize>,
    /// Return unit text (default true). False lists the units only.
    #[serde(default = "yes")]
    pub include_text: bool,
    /// Return binary units as base64 (default false).
    #[serde(default)]
    pub include_binary: bool,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct SourceUnitOut {
    pub id: String,
    pub location: String,
    pub language: String,
    /// Native item or `dxl`.
    pub storage: String,
    /// Line endings of the stored text; text is returned with LF line endings when the stored
    /// text consistently uses CRLF, and converted back on update.
    pub line_ending: LineEnding,
    pub lines: usize,
    pub bytes: usize,
    /// SHA-256 of the returned text (pass as expected_sha256 to design_update_source).
    pub sha256: String,
    pub editable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub excerpt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base64: Option<String>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct GetSourceResult {
    pub element: DesignEntry,
    pub units: Vec<SourceUnitOut>,
}

fn unit_out(u: &Unit, include_text: bool, include_binary: bool, range: Option<(usize, usize)>) -> SourceUnitOut {
    let (text, bytes, le, lines, sha) = match &u.content {
        Content::Text(t) => {
            let ed = source::to_editable(t);
            let sha = sha256_hex(ed.as_bytes());
            (Some(ed), t.len(), source::line_ending(t), t.split('\n').count(), sha)
        }
        Content::Binary(b) => (None, b.len(), LineEnding::None, 0, sha256_hex(b)),
    };
    let excerpt = match (range, &text) {
        (Some((s, e)), Some(t)) => Some(source::excerpt(t, s, e)),
        _ => None,
    };
    let base64 = match &u.content {
        Content::Binary(b) if include_binary => Some(base64::Engine::encode(&base64::engine::general_purpose::STANDARD, b)),
        _ => None,
    };
    SourceUnitOut {
        id: u.id.clone(),
        location: u.location.clone(),
        language: u.language.clone(),
        storage: u.storage.describe(),
        line_ending: le,
        lines,
        bytes,
        sha256: sha,
        editable: matches!(u.content, Content::Text(_)) || matches!(u.storage, Storage::File { .. }),
        text: if include_text && excerpt.is_none() { text } else { None },
        excerpt,
        base64,
    }
}

pub fn get_source(s: &mut Session, a: GetSourceArgs) -> Result<GetSourceResult> {
    s.with_db(&a.database_path, Access::Read, |s, db| {
        let e = element::resolve(db, &selector(a.design_type, &a.name, &a.unid, &a.note_id))?;
        let note = open_full(db, &e)?;
        let (all, _) = units(s, db, &note, &e)?;
        let mut chosen: Vec<&Unit> = match &a.unit {
            Some(id) => vec![pick(&all, Some(id))?],
            None => all.iter().collect(),
        };
        if let Some(l) = &a.language {
            chosen.retain(|u| u.language.eq_ignore_ascii_case(l));
        }
        let range = match (a.start_line, a.end_line) {
            (None, None) => None,
            (s0, e0) => {
                if chosen.len() != 1 {
                    return Err(DominoError::invalid("start_line/end_line need exactly one unit; pass `unit`"));
                }
                Some((s0.unwrap_or(1), e0.unwrap_or(usize::MAX)))
            }
        };
        let units: Vec<SourceUnitOut> = chosen.iter().map(|u| unit_out(u, a.include_text, a.include_binary, range)).collect();
        let total: usize = units.iter().map(|u| u.text.as_ref().map(String::len).unwrap_or(0) + u.base64.as_ref().map(String::len).unwrap_or(0)).sum();
        if total > s.config.max_content_bytes {
            return Err(DominoError::new(
                ErrorCode::ResponseTooLarge,
                format!("source text totals {total} bytes (limit {}); request one unit, a line range, or include_text=false", s.config.max_content_bytes),
            ));
        }
        Ok(GetSourceResult { element: e, units })
    })
}

// ---------------------------------------------------------------------------------------------
// design_update_source
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Deserialize, Serialize, schemars::JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EditOperation {
    /// Replace the whole unit with `content` (or `content_base64` for binary file content).
    ReplaceAll,
    /// Replace `old_text` by `new_text`; fails unless it occurs exactly `expected_matches` times.
    ReplaceText,
    /// Several exact replacements applied in order, each with its own expected count.
    Replacements,
    /// Replace lines `start_line`..=`end_line` with `new_text`.
    ReplaceLines,
    /// Apply a unified diff (`patch`); hunks must match exactly.
    Patch,
}

#[derive(Debug, Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Replacement {
    pub old_text: String,
    pub new_text: String,
    #[serde(default = "one")]
    pub expected_matches: usize,
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateSourceArgs {
    pub database_path: String,
    pub design_type: Option<DesignType>,
    pub name: Option<String>,
    pub unid: Option<String>,
    pub note_id: Option<String>,
    /// Unit id from design_get_source (default: the element's main `source` unit).
    pub unit: Option<String>,
    /// Optional assertion of the unit's language.
    pub language: Option<String>,
    pub operation: EditOperation,
    pub content: Option<String>,
    pub content_base64: Option<String>,
    pub old_text: Option<String>,
    pub new_text: Option<String>,
    #[serde(default = "one")]
    pub expected_matches: usize,
    #[serde(default)]
    pub replacements: Vec<Replacement>,
    pub start_line: Option<usize>,
    pub end_line: Option<usize>,
    pub patch: Option<String>,
    /// Fail with REVISION_CONFLICT unless the element still has this revision.
    pub expected_revision: Option<String>,
    /// Fail unless the unit text still has this SHA-256 (from design_get_source).
    pub expected_sha256: Option<String>,
    /// Compile LotusScript / validate formulas before saving (default true).
    #[serde(default = "yes")]
    pub compile: bool,
    /// Save even when LotusScript compilation fails (default false: nothing is saved).
    #[serde(default)]
    pub save_on_compile_error: bool,
    /// Compute the change (and compile in memory where possible) without saving.
    #[serde(default)]
    pub dry_run: bool,
    pub snapshot: Option<bool>,
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Compilation {
    pub status: CompileState,
    /// True when this kind of source must be compiled before it runs (LotusScript, formulas,
    /// XPages, Java); `status` says whether that happened.
    pub required: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub native_status: Option<u16>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<Diagnostic>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct UpdateSourceResult {
    pub element: DesignEntry,
    pub unit: String,
    pub changed: bool,
    pub dry_run: bool,
    pub source_saved: bool,
    /// The saved element was re-read and its unit holds exactly the new source.
    pub design_verified: bool,
    pub compilation: Compilation,
    /// Never true: this server does not execute design elements to verify behaviour.
    pub runtime_verified: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_revision: Option<String>,
    pub diff: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signature: Option<SignatureInfo>,
    /// Generated artifacts that still reflect the previous source (XPages classes).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub stale_artifacts: Vec<String>,
    pub warnings: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot_id: Option<String>,
}

fn apply_edit(a: &UpdateSourceArgs, current: &str) -> Result<String> {
    let need = |v: &Option<String>, n: &str| v.clone().ok_or_else(|| DominoError::invalid(format!("operation {:?} needs `{n}`", a.operation)));
    match a.operation {
        EditOperation::ReplaceAll => need(&a.content, "content"),
        EditOperation::ReplaceText => source::replace_exact(current, &need(&a.old_text, "old_text")?, &need(&a.new_text, "new_text")?, a.expected_matches),
        EditOperation::Replacements => {
            if a.replacements.is_empty() {
                return Err(DominoError::invalid("operation replacements needs a non-empty `replacements` list"));
            }
            let mut t = current.to_string();
            for (i, r) in a.replacements.iter().enumerate() {
                t = source::replace_exact(&t, &r.old_text, &r.new_text, r.expected_matches).map_err(|e| DominoError { message: format!("replacement {}: {}", i + 1, e.message), ..e })?;
            }
            Ok(t)
        }
        EditOperation::ReplaceLines => {
            let (s, e) = (a.start_line.ok_or_else(|| DominoError::invalid("replace_lines needs start_line"))?, a.end_line.or(a.start_line).unwrap());
            source::replace_lines(current, s, e, &need(&a.new_text, "new_text")?)
        }
        EditOperation::Patch => source::apply_patch(current, &need(&a.patch, "patch")?),
    }
}

/// XPages compiled artifacts present on the note.
fn xsp_artifacts(note: &Note) -> Vec<String> {
    let mut v: Vec<String> = note
        .items()
        .into_iter()
        .map(|i| i.name)
        .filter(|n| n.starts_with("$ClassData") || n.eq_ignore_ascii_case("$ClassIndexItem"))
        .collect();
    v.dedup();
    v
}

pub fn update_source(s: &mut Session, a: UpdateSourceArgs) -> Result<UpdateSourceResult> {
    let access = if a.dry_run { Access::Read } else { Access::Write };
    s.with_db(&a.database_path, access, |s, db| {
        let target = element::resolve(db, &selector(a.design_type, &a.name, &a.unid, &a.note_id))?;
        if let Some(r) = &a.expected_revision {
            if *r != target.revision {
                return Err(DominoError::new(ErrorCode::RevisionConflict, format!("{} '{}' was modified: expected revision {r}, current revision {}", target.design_type, target.name, target.revision))
                    .with_details(serde_json::json!({ "expected_revision": r, "current_revision": target.revision })));
            }
        }
        let note = open_full(db, &target)?;
        let (all, dxl) = units(s, db, &note, &target)?;
        let unit = pick(&all, a.unit.as_deref())?.clone();
        if let Some(l) = &a.language {
            if !unit.language.eq_ignore_ascii_case(l) {
                return Err(DominoError::invalid(format!("unit '{}' is {}, not {l}", unit.id, unit.language)));
            }
        }
        // Compute the new content.
        let (new_content, old_text, new_text) = if let Some(b64) = &a.content_base64 {
            if a.operation != EditOperation::ReplaceAll || !matches!(unit.storage, Storage::File { .. }) {
                return Err(DominoError::invalid("content_base64 is only accepted with operation replace_all on file content"));
            }
            let bytes = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, b64)
                .map_err(|e| DominoError::invalid(format!("content_base64 is not valid base64: {e}")))?;
            let old_desc = match &unit.content {
                Content::Binary(b) => format!("<{} bytes>", b.len()),
                Content::Text(t) => source::to_editable(t),
            };
            let new_desc = String::from_utf8(bytes.clone()).unwrap_or_else(|e| format!("<{} bytes>", e.as_bytes().len()));
            (Content::Binary(bytes), old_desc, new_desc)
        } else {
            match &unit.content {
                Content::Binary(_) => return Err(DominoError::invalid("binary content can only be replaced with operation replace_all and content_base64")),
                Content::Text(stored) => {
                    let current = source::to_editable(stored);
                    if let Some(h) = &a.expected_sha256 {
                        if !h.eq_ignore_ascii_case(&sha256_hex(current.as_bytes())) {
                            return Err(DominoError::new(ErrorCode::RevisionConflict, format!("unit '{}' changed since it was read (sha256 mismatch)", unit.id)));
                        }
                    }
                    let edited = apply_edit(&a, &current)?;
                    let restored = source::from_editable(&edited, source::line_ending(stored));
                    (Content::Text(restored), current, edited)
                }
            }
        };
        // Text written to file content is stored as bytes; compare like with like.
        let new_content = match (&unit.storage, new_content) {
            (Storage::File { .. }, Content::Binary(b)) if matches!(unit.content, Content::Text(_)) && std::str::from_utf8(&b).is_ok() && !b.contains(&0) => Content::Text(String::from_utf8(b).unwrap()),
            (_, c) => c,
        };
        let diff = source::unified(&old_text, &new_text, &unit.id);
        let lang = unit.language.clone();
        let kind = compile_kind(&lang, target.design_type);
        let mut warnings = Vec::new();
        let xsp = matches!(target.design_type, DesignType::Xpage | DesignType::CustomControl);
        let stale = if xsp { xsp_artifacts(&note) } else { Vec::new() };
        let unsupported_note = || Compilation {
            status: CompileState::Unsupported,
            required: true,
            native_status: None,
            diagnostics: vec![],
            note: Some("The Domino C API provides no XPages compiler. The saved source takes effect only after the application is rebuilt with an XPages-capable build; until then the XPages runtime keeps using the previously compiled classes listed in stale_artifacts.".into()),
        };
        if new_content == unit.content {
            return Ok(UpdateSourceResult {
                element: target.clone(),
                unit: unit.id.clone(),
                changed: false,
                dry_run: a.dry_run,
                source_saved: false,
                design_verified: true,
                compilation: Compilation { status: CompileState::NotRequested, required: kind != CompileState::NotApplicable, native_status: None, diagnostics: vec![], note: Some("source unchanged".into()) },
                runtime_verified: false,
                previous_revision: None,
                diff,
                signature: None,
                stale_artifacts: vec![],
                warnings,
                snapshot_id: None,
            });
        }
        // Formula syntax is checked before anything is written (formula agents store the
        // compiled formula, so this is their compilation).
        if lang == "formula" {
            if let Content::Text(t) = &new_content {
                if let Err(Ok(d)) = crate::formula::compile(t) {
                    return Err(DominoError::new(ErrorCode::CompilationFailed, format!("formula syntax error at line {}, column {}: {}", d.line, d.column, d.message))
                        .with_details(serde_json::json!({ "diagnostics": [{"line": d.line, "column": d.column, "message": d.message, "location": unit.id}], "source_saved": false, "diff": diff })));
                }
            }
        }

        // XSP / xsp-config sources must stay well-formed XML; there is no compiler to catch it.
        if matches!(lang.as_str(), "xsp") || (lang == "xml" && unit.id == "config") {
            if let Content::Text(t) = &new_content {
                if let Err(err) = roxmltree::Document::parse(t) {
                    if !a.save_on_compile_error {
                        let pos = err.pos();
                        return Err(DominoError::new(ErrorCode::CompilationFailed, format!("the new source is not well-formed XML (line {}, column {}): {err}; nothing was saved", pos.row, pos.col))
                            .with_details(serde_json::json!({ "diagnostics": [{"line": pos.row, "column": pos.col, "message": err.to_string(), "location": unit.id}], "source_saved": false, "diff": diff })));
                    }
                    warnings.push(format!("saved XML that is not well-formed: {err}"));
                }
            }
        }

        if unit.storage.is_dxl() {
            return update_via_dxl(s, db, &a, &target, note, &unit, dxl.unwrap_or_default(), &new_content, diff, kind);
        }

        // Native path: write into the in-memory note, compile, then save.
        let before_sig = element::signature(&note);
        source::write_native(&note, &unit, &new_content)?;
        let mut compilation = match kind {
            CompileState::Compiled if lang == "formula" => Compilation { status: CompileState::Compiled, required: true, native_status: None, diagnostics: vec![], note: Some("formula compiled with NSFFormulaCompile".into()) },
            CompileState::Compiled if a.compile => {
                let mut c = ls_compilation(compile::lotusscript(db, &note));
                locate_ls(&note, std::slice::from_ref(&unit), &mut c.diagnostics);
                c
            }
            CompileState::Compiled => Compilation { status: CompileState::NotRequested, required: true, native_status: None, diagnostics: vec![], note: Some("LotusScript was not compiled; the stored object code no longer matches the source".into()) },
            CompileState::Unsupported if xsp => unsupported_note(),
            other => Compilation { status: other, required: other == CompileState::Unsupported, native_status: None, diagnostics: vec![], note: None },
        };
        let failed = compilation.status == CompileState::Failed;
        if a.dry_run || (failed && !a.save_on_compile_error) {
            if failed && !a.dry_run {
                return Err(DominoError::new(ErrorCode::CompilationFailed, format!("LotusScript compilation failed; nothing was saved: {}", compilation.diagnostics.first().map(|d| d.message.as_str()).unwrap_or("see diagnostics")))
                    .with_details(serde_json::json!({ "compilation": compilation, "source_saved": false, "diff": diff })));
            }
            return Ok(UpdateSourceResult {
                element: target.clone(),
                unit: unit.id.clone(),
                changed: true,
                dry_run: true,
                source_saved: false,
                design_verified: false,
                compilation,
                runtime_verified: false,
                previous_revision: None,
                diff,
                signature: None,
                stale_artifacts: stale,
                warnings,
                snapshot_id: None,
            });
        }
        let snapshot_id = if a.snapshot.unwrap_or(s.config.snapshots.enabled) {
            Some(Store::new(&s.config.snapshots).create(db, &a.database_path, std::slice::from_ref(&target), "before design_update_source", None)?.id)
        } else {
            None
        };
        if failed {
            warnings.push("saved despite LotusScript compile errors (save_on_compile_error=true)".into());
            compilation.required = true;
        }
        note.update(0).map_err(|e| if e.code == ErrorCode::ServerUnavailable { e.with_code(ErrorCode::OutcomeUnknown) } else { e })?;
        drop(note);
        let after = reread(db, &target.unid)?;
        let full = open_full(db, &after)?;
        let reread_units = source::native_units(&full, &after, usize::MAX)?;
        let verified = reread_units.iter().any(|u| u.id == unit.id && u.content == new_content);
        if !verified {
            warnings.push("the re-read source differs from what was written".into());
        }
        let sig = element::signature(&full);
        warnings.extend(element::signature_warning(&after.name, &before_sig, &sig));
        Ok(UpdateSourceResult {
            element: after,
            unit: unit.id.clone(),
            changed: true,
            dry_run: false,
            source_saved: true,
            design_verified: verified,
            compilation,
            runtime_verified: false,
            previous_revision: Some(target.revision.clone()),
            diff,
            signature: Some(sig),
            stale_artifacts: stale,
            warnings,
            snapshot_id,
        })
    })
}

fn ls_compilation(r: LsCompileResult) -> Compilation {
    Compilation {
        required: true,
        status: r.status,
        native_status: r.native_status,
        diagnostics: r.diagnostics,
        note: r.native_message,
    }
}

/// How a Designer-DXL replacement of one element is written.
pub(crate) struct DxlWrite<'a> {
    /// Database path as given by the caller (snapshots record it).
    pub path: &'a str,
    pub compile: bool,
    pub save_on_compile_error: bool,
    pub snapshot: Option<bool>,
    pub reason: &'a str,
    /// Items not to carry over from the previous version (e.g. placeholders of removed fields).
    pub drop_items: &'a [String],
    /// Edited LotusScript units, to restate compiler lines in their terms.
    pub edited_units: &'a [Unit],
    /// Included in error details.
    pub diff: &'a str,
    /// Compilation reported when no LotusScript is compiled.
    pub fallback: Compilation,
}

pub(crate) struct DxlWritten {
    pub after: DesignEntry,
    pub compilation: Compilation,
    pub preserved: Vec<String>,
    pub warnings: Vec<String>,
    pub signature: SignatureInfo,
    pub snapshot_id: Option<String>,
    /// Designer DXL of the stored element after the write.
    pub dxl: String,
}

/// Replaces `target` with `new_dxl` (Designer DXL of the same element) through the native
/// importer: UNID forced, documents/ACL/database properties ignored, items the DXL cannot carry
/// copied back from `old`, importer-stamped duplicates collapsed, then the stored note's
/// LotusScript compiled; on compile errors the previous version is written back.
pub(crate) fn write_dxl(s: &Session, db: &Database, target: &DesignEntry, old: Note, new_dxl: &str, w: DxlWrite) -> Result<DxlWritten> {
    let before_sig = element::signature(&old);
    let text = crate::dxl::set_identity(new_dxl, Some(&target.unid))?;
    let snapshot_id = if w.snapshot.unwrap_or(s.config.snapshots.enabled) {
        Some(Store::new(&s.config.snapshots).create(db, w.path, std::slice::from_ref(target), w.reason, None)?.id)
    } else {
        None
    };
    let importer = Importer::new(&ImportOptions {
        design: ImportMode::ReplaceElseIgnore,
        documents: ImportMode::Ignore,
        acl: ImportMode::Ignore,
        replace_db_properties: false,
        replica_required: false,
        compile_lotusscript: w.compile,
    })?;
    let r = importer.import(db, text.as_bytes()).map_err(|e| {
        let mut d = e.details.clone().unwrap_or_else(|| serde_json::json!({}));
        d["snapshot_id"] = serde_json::json!(snapshot_id);
        d["saved"] = serde_json::json!(false);
        e.with_details(d)
    })?;
    let mut warnings = Vec::new();
    let after = reread(db, &target.unid)?;
    if after.revision == target.revision || r.note_ids.is_empty() {
        return Err(DominoError::new(ErrorCode::InvalidDxl, "the importer did not replace the element").with_details(serde_json::json!({ "dxl_log": r.log, "snapshot_id": snapshot_id })));
    }
    // Preserve items the Designer DXL could not carry.
    let new_note = open_full(db, &after)?;
    let tidied = super::design::repair_import_artifacts(&new_note)?;
    let have: std::collections::HashSet<String> = new_note.items().iter().map(|i| i.name.to_ascii_lowercase()).collect();
    let dropped: std::collections::HashSet<String> = w.drop_items.iter().map(|n| n.to_ascii_lowercase()).collect();
    let mut restored = Vec::new();
    for it in old.items() {
        let n = it.name.to_ascii_lowercase();
        if !have.contains(&n) && !never_preserve(&n) && !dropped.contains(&n) {
            new_note.copy_item_from(&it)?;
            if !restored.contains(&it.name) {
                restored.push(it.name.clone());
            }
        }
    }
    // LotusScript check on the stored element.
    let mut compilation = if w.compile && compile::has_lotusscript(&new_note, &after) {
        let mut c = ls_compilation(compile::lotusscript(db, &new_note));
        locate_ls(&new_note, w.edited_units, &mut c.diagnostics);
        c
    } else {
        w.fallback
    };
    if compilation.status == CompileState::Failed && !w.save_on_compile_error {
        drop(new_note);
        // Write the previous version back over the imported one.
        old.update(domino_sys::UPDATE_FORCE).map_err(|e| DominoError { message: format!("compile failed and restoring the previous version failed too: {}", e.message), ..e })?;
        return Err(DominoError::new(ErrorCode::CompilationFailed, format!("LotusScript compilation failed; the previous version was restored: {}", compilation.diagnostics.first().map(|d| d.message.as_str()).unwrap_or("see diagnostics")))
            .with_details(serde_json::json!({ "compilation": compilation, "saved": false, "rolled_back": true, "snapshot_id": snapshot_id, "diff": w.diff })));
    }
    if compilation.status == CompileState::Failed {
        warnings.push("saved despite LotusScript compile errors (save_on_compile_error=true)".into());
        compilation.required = true;
    }
    if tidied || !restored.is_empty() || compilation.status == CompileState::Compiled {
        new_note.update(0)?;
    }
    drop(new_note);
    let after = reread(db, &target.unid)?;
    let full = open_full(db, &after)?;
    let dxl = Exporter::new(ExportFormat::Dxl, usize::MAX)?.export_note(&full)?;
    if !restored.is_empty() {
        warnings.push(format!("preserved items not represented in DXL: {}", restored.join(", ")));
    }
    let signature = element::signature(&full);
    warnings.extend(element::signature_warning(&after.name, &before_sig, &signature));
    Ok(DxlWritten { after, compilation, preserved: restored, warnings, signature, snapshot_id, dxl })
}

/// Updates code embedded in a Designer-DXL element by splicing the unit into the exported DXL
/// and writing it back with [`write_dxl`].
#[allow(clippy::too_many_arguments)]
fn update_via_dxl(
    s: &Session,
    db: &Database,
    a: &UpdateSourceArgs,
    target: &DesignEntry,
    old: Note,
    unit: &Unit,
    dxl: String,
    new_content: &Content,
    diff: String,
    kind: CompileState,
) -> Result<UpdateSourceResult> {
    let Content::Text(new_text) = new_content else { return Err(DominoError::internal("DXL units are text")) };
    let Storage::Dxl { path } = &unit.storage else { return Err(DominoError::internal("not a DXL unit")) };
    let spliced = source::splice_dxl(&dxl, path, new_text)?;
    let fallback = Compilation {
        status: if unit.language == "formula" { CompileState::Compiled } else if kind == CompileState::Compiled { CompileState::NotRequested } else { kind },
        required: kind != CompileState::NotApplicable,
        native_status: None,
        diagnostics: vec![],
        note: (unit.language == "formula").then(|| "formula syntax checked with NSFFormulaCompile before saving".into()),
    };
    if a.dry_run {
        let mut c = fallback;
        if unit.language == "lotusscript" {
            c.note = Some("LotusScript embedded in this element is compiled after the import; a dry run cannot compile it".into());
        }
        return Ok(UpdateSourceResult {
            element: target.clone(),
            unit: unit.id.clone(),
            changed: true,
            dry_run: true,
            source_saved: false,
            design_verified: false,
            compilation: c,
            runtime_verified: false,
            previous_revision: None,
            diff,
            signature: None,
            stale_artifacts: vec![],
            warnings: vec![],
            snapshot_id: None,
        });
    }
    let edited = Unit { content: new_content.clone(), ..unit.clone() };
    let w = write_dxl(
        s,
        db,
        target,
        old,
        &spliced,
        DxlWrite {
            path: &a.database_path,
            compile: a.compile,
            save_on_compile_error: a.save_on_compile_error,
            snapshot: a.snapshot,
            reason: "before design_update_source",
            drop_items: &[],
            edited_units: std::slice::from_ref(&edited),
            diff: &diff,
            fallback,
        },
    )?;
    let verified = source::dxl_units(&w.dxl)?.into_iter().any(|u| u.id == unit.id && text_of(&u).map(|t| t.trim_end() == new_text.trim_end()).unwrap_or(false));
    let mut warnings = w.warnings;
    if !verified {
        warnings.insert(0, "the re-read unit differs from the requested text (the importer may normalize whitespace)".into());
    }
    Ok(UpdateSourceResult {
        element: w.after,
        unit: unit.id.clone(),
        changed: true,
        dry_run: false,
        source_saved: true,
        design_verified: verified,
        compilation: w.compilation,
        runtime_verified: false,
        previous_revision: Some(target.revision.clone()),
        diff,
        signature: Some(w.signature),
        stale_artifacts: vec![],
        warnings,
        snapshot_id: w.snapshot_id,
    })
}

fn never_preserve(n: &str) -> bool {
    n.ends_with("_o")
        || n.contains("script")
        || n.starts_with("$formula")
        || n.starts_with("$assist")
        || matches!(n, "$body" | "$file" | "$filedata" | "$signature" | "$sealdata" | "$seal" | "$revisions" | "$updatedby" | "$title" | "$flags" | "$flagsext" | "$class")
}

// ---------------------------------------------------------------------------------------------
// design_compile / design_validate
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CompileArgs {
    pub database_path: String,
    pub design_type: Option<DesignType>,
    pub name: Option<String>,
    pub unid: Option<String>,
    pub note_id: Option<String>,
    /// Save the regenerated LotusScript object code when compilation succeeds (default true).
    #[serde(default = "yes")]
    pub save: bool,
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct FormulaCheck {
    pub checked: usize,
    pub errors: Vec<Diagnostic>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct CompileResult {
    pub element: DesignEntry,
    /// Overall: compiled, failed, unsupported or not_applicable.
    pub status: CompileState,
    pub lotusscript: LsCompileResult,
    pub formulas: FormulaCheck,
    /// Languages present that have no native compiler (xsp, java).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unsupported: Vec<String>,
    pub saved: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signature: Option<SignatureInfo>,
    pub warnings: Vec<String>,
}

fn check_formulas(units: &[Unit]) -> FormulaCheck {
    let mut errors = Vec::new();
    let mut checked = 0;
    for u in units.iter().filter(|u| u.language == "formula") {
        let Some(t) = text_of(u) else { continue };
        if t.trim().is_empty() {
            continue;
        }
        checked += 1;
        match crate::formula::compile(t) {
            Ok(_) => {}
            Err(Ok(d)) => errors.push(Diagnostic { line: Some(d.line), module_line: None, column: Some(d.column), message: d.message, location: Some(u.id.clone()) }),
            Err(Err(e)) => errors.push(Diagnostic { line: None, module_line: None, column: None, message: e.message, location: Some(u.id.clone()) }),
        }
    }
    FormulaCheck { checked, errors }
}

/// Formula syntax and in-memory LotusScript compilation of a loaded element. The note's
/// object code is regenerated in memory only; nothing is saved.
pub(crate) struct Checked {
    pub formulas: FormulaCheck,
    pub unsupported: Vec<String>,
    pub lotusscript: LsCompileResult,
}

impl Checked {
    pub fn status(&self) -> CompileState {
        if self.lotusscript.status == CompileState::Failed || !self.formulas.errors.is_empty() {
            CompileState::Failed
        } else if self.lotusscript.status == CompileState::Compiled || self.formulas.checked > 0 {
            if self.unsupported.is_empty() { CompileState::Compiled } else { CompileState::Unsupported }
        } else if !self.unsupported.is_empty() {
            CompileState::Unsupported
        } else {
            CompileState::NotApplicable
        }
    }
}

pub(crate) fn check_loaded(db: &Database, note: &Note, e: &DesignEntry, units: &[Unit]) -> Checked {
    let formulas = check_formulas(units);
    let mut unsupported: Vec<String> = units.iter().filter(|u| compile_kind(&u.language, e.design_type) == CompileState::Unsupported).map(|u| u.language.clone()).collect();
    unsupported.sort();
    unsupported.dedup();
    let lotusscript = if compile::has_lotusscript(note, e) {
        let mut r = compile::lotusscript(db, note);
        locate_ls(note, units, &mut r.diagnostics);
        r
    } else {
        LsCompileResult { status: CompileState::NotApplicable, native_status: None, native_message: None, diagnostics: vec![] }
    };
    Checked { formulas, unsupported, lotusscript }
}

pub(crate) fn compile_element(s: &Session, db: &Database, e: &DesignEntry, save: bool) -> Result<CompileResult> {
    let note = open_full(db, e)?;
    let (units, _) = units(s, db, &note, e)?;
    let checked = check_loaded(db, &note, e, &units);
    let status = checked.status();
    let Checked { formulas, unsupported, lotusscript } = checked;
    let mut warnings = Vec::new();
    let mut saved = false;
    let mut signature = None;
    let mut element = e.clone();
    if save && lotusscript.status == CompileState::Compiled {
        note.update(0).map_err(|err| if err.code == ErrorCode::ServerUnavailable { err.with_code(ErrorCode::OutcomeUnknown) } else { err })?;
        saved = true;
        drop(note);
        element = reread(db, &e.unid)?;
        let full = open_full(db, &element)?;
        let sig = element::signature(&full);
        if sig.signed && !sig.valid {
            warnings.push("saving the recompiled object code invalidated the signature; sign the element again with design_sign".into());
        }
        signature = Some(sig);
    }
    Ok(CompileResult { element, status, lotusscript, formulas, unsupported, saved, signature, warnings })
}

pub fn compile_design(s: &mut Session, a: CompileArgs) -> Result<CompileResult> {
    let access = if a.save { Access::Write } else { Access::Read };
    s.with_db(&a.database_path, access, |s, db| {
        let e = element::resolve(db, &selector(a.design_type, &a.name, &a.unid, &a.note_id))?;
        compile_element(s, db, &e, a.save)
    })
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ValidateArgs {
    pub database_path: String,
    pub design_type: Option<DesignType>,
    pub name: Option<String>,
    pub unid: Option<String>,
    pub note_id: Option<String>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct Problem {
    /// error or warning.
    pub severity: String,
    /// lotusscript, formula, xsp, dependency, signature, dxl.
    pub kind: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<u32>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ValidateResult {
    pub element: DesignEntry,
    pub valid: bool,
    pub problems: Vec<Problem>,
    pub compilation: CompileState,
    /// What was checked.
    pub checks: Vec<String>,
}

/// LotusScript `Use "Library"` statements (outside comments and strings is approximated by
/// requiring the statement at the start of a line).
pub fn ls_uses(src: &str) -> Vec<String> {
    static RE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r#"(?im)^\s*use\s+"([^"]+)""#).unwrap());
    RE.captures_iter(src).map(|c| c[1].to_string()).collect()
}

pub fn validate(s: &mut Session, a: ValidateArgs) -> Result<ValidateResult> {
    s.with_db(&a.database_path, Access::Read, |s, db| {
        let e = element::resolve(db, &selector(a.design_type, &a.name, &a.unid, &a.note_id))?;
        let libs: Vec<String> = element::enumerate(db, &[DesignType::ScriptLibrary, DesignType::JavaLibrary])?.into_iter().flat_map(|l| std::iter::once(l.name).chain(l.aliases)).collect();
        validate_element(s, db, e, &libs)
    })
}

/// Validation of one element; `libs` are the names and aliases of the database's script and
/// Java libraries (for `Use` checks).
pub(crate) fn validate_element(s: &Session, db: &Database, e: DesignEntry, libs: &[String]) -> Result<ValidateResult> {
    let note = open_full(db, &e)?;
    let (units, _) = units(s, db, &note, &e)?;
    Ok(validate_loaded(db, e, &note, &units, libs))
}

/// Validation of a loaded element. The signature is verified before the in-memory
/// LotusScript compilation replaces the object code items.
pub(crate) fn validate_loaded(db: &Database, e: DesignEntry, note: &Note, units: &[Unit], libs: &[String]) -> ValidateResult {
    let sig = element::signature(note);
    let c = check_loaded(db, note, &e, units);
    let mut problems = Vec::new();
    let mut checks = vec!["formula syntax".to_string()];
    if c.lotusscript.status != CompileState::NotApplicable {
        checks.push("lotusscript compilation (in memory, not saved)".into());
    }
    for d in &c.lotusscript.diagnostics {
        problems.push(Problem { severity: "error".into(), kind: "lotusscript".into(), message: d.message.clone(), location: d.location.clone(), line: d.line, column: None });
    }
    if c.lotusscript.status == CompileState::Failed && c.lotusscript.diagnostics.is_empty() {
        problems.push(Problem { severity: "error".into(), kind: "lotusscript".into(), message: c.lotusscript.native_message.clone().unwrap_or_else(|| "LotusScript compilation failed".into()), location: None, line: None, column: None });
    }
    for d in &c.formulas.errors {
        problems.push(Problem { severity: "error".into(), kind: "formula".into(), message: d.message.clone(), location: d.location.clone(), line: d.line, column: d.column });
    }
    // LotusScript library dependencies.
    for u in units.iter().filter(|u| u.language == "lotusscript") {
        if let Some(t) = text_of(u) {
            checks.push(format!("Use dependencies of {}", u.id));
            for dep in ls_uses(t) {
                if !libs.iter().any(|l| l.eq_ignore_ascii_case(&dep)) {
                    problems.push(Problem { severity: "error".into(), kind: "dependency".into(), message: format!("script library '{dep}' (Use \"{dep}\") does not exist in this database"), location: Some(u.id.clone()), line: None, column: None });
                }
            }
        }
    }
    // XSP sources must be well-formed XML.
    for u in units.iter().filter(|u| u.language == "xsp" || (u.language == "xml" && u.id == "config")) {
        if let Some(t) = text_of(u) {
            checks.push(format!("well-formed XML of {}", u.id));
            if let Err(err) = roxmltree::Document::parse(t) {
                let pos = err.pos();
                problems.push(Problem { severity: "error".into(), kind: "xsp".into(), message: err.to_string(), location: Some(u.id.clone()), line: Some(pos.row), column: Some(pos.col) });
            }
        }
    }
    for lang in &c.unsupported {
        let scope = if lang == "xsp" { "only XML well-formedness was checked" } else { "it was not checked" };
        problems.push(Problem { severity: "warning".into(), kind: lang.clone(), message: format!("{lang} code cannot be compiled through the C API; {scope}"), location: None, line: None, column: None });
    }
    if sig.signed && !sig.valid {
        problems.push(Problem { severity: "warning".into(), kind: "signature".into(), message: format!("signature does not verify: {}", sig.problem.unwrap_or_default()), location: None, line: None, column: None });
    }
    let valid = !problems.iter().any(|p| p.severity == "error");
    ValidateResult { element: e, valid, problems, compilation: c.status(), checks }
}

#[cfg(test)]
mod tests {
    #[test]
    fn uses() {
        let src = "Option Public\nUse \"DiscussionRoutines\"\n  use \"lsResources\"\n' Use \"Commented\" is a comment\nDim x";
        assert_eq!(super::ls_uses(src), vec!["DiscussionRoutines", "lsResources"]);
    }
}
