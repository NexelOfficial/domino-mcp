//! Generic design element operations: listing, reading, DXL export/import, create/update via
//! DXL, delete, rename, copy, snapshots and diffs.

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::database::Database;
use crate::design::capability::{self, DesignCapability};
use crate::design::element::{self, DesignEntry, DesignSelector, SignatureInfo};
use crate::design::snapshot::{self, Manifest, Store};
use crate::design::DesignType;
use crate::dxl::{self, DxlElement, ExportFormat, Exporter, ImportMode, ImportOptions, Importer, LogEntry};
use crate::error::{DominoError, ErrorCode, Result};
use crate::item;
use crate::note::{Note, NoteRef};
use crate::util::{parse_note_id, parse_unid};
use crate::{Access, Session};

const FILE_EXPORT_LIMIT: usize = 512 * 1024 * 1024;

// ---------------------------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------------------------

pub(crate) fn selector(design_type: Option<DesignType>, name: &Option<String>, unid: &Option<String>, note_id: &Option<String>) -> DesignSelector {
    DesignSelector { design_type, name: name.clone(), unid: unid.clone(), note_id: note_id.clone() }
}

fn note_id(e: &DesignEntry) -> Result<u32> {
    parse_note_id(&e.note_id).ok_or_else(|| DominoError::internal("bad note id"))
}

/// Opens the full design note (raw MIME, so nothing is converted).
pub(crate) fn open_full(db: &Database, e: &DesignEntry) -> Result<Note> {
    Note::open(db, &NoteRef::Id(note_id(e)?), domino_sys::OPEN_RAW_MIME)
}

pub(crate) fn reread(db: &Database, unid: &str) -> Result<DesignEntry> {
    let u = parse_unid(unid).ok_or_else(|| DominoError::internal("bad unid"))?;
    let note = Note::open(db, &NoteRef::Unid(u), domino_sys::OPEN_SUMMARY)?;
    Ok(element::entry(&note))
}

pub(crate) fn check_revision(e: &DesignEntry, expected: Option<&str>) -> Result<()> {
    match expected {
        Some(r) if r != e.revision => Err(DominoError::new(
            ErrorCode::RevisionConflict,
            format!("{} '{}' was modified: expected revision {r}, current revision {}", e.design_type, e.name, e.revision),
        )
        .with_details(serde_json::json!({ "expected_revision": r, "current_revision": e.revision }))),
        _ => Ok(()),
    }
}

/// Takes a pre-change snapshot when requested (or when enabled by configuration).
pub(crate) fn maybe_snapshot(s: &Session, db: &Database, path: &str, entries: &[DesignEntry], reason: &str, requested: Option<bool>) -> Result<Option<String>> {
    let want = requested.unwrap_or(s.config.snapshots.enabled);
    if !want || entries.is_empty() {
        return Ok(None);
    }
    let m = Store::new(&s.config.snapshots).create(db, path, entries, reason, None)?;
    Ok(Some(m.id))
}

fn read_input(s: &Session, dxl: &Option<String>, input_path: &Option<String>) -> Result<String> {
    match (dxl, input_path) {
        (Some(_), Some(_)) => Err(DominoError::invalid("provide either dxl or input_path, not both")),
        (None, None) => Err(DominoError::invalid("provide dxl or input_path")),
        (Some(d), None) => Ok(d.clone()),
        (None, Some(p)) => {
            let path = PathBuf::from(p);
            s.config.filesystem.check(&path)?;
            let meta = std::fs::metadata(&path).map_err(|e| DominoError::invalid(format!("cannot read '{p}': {e}")))?;
            if meta.len() as usize > FILE_EXPORT_LIMIT {
                return Err(DominoError::new(ErrorCode::ResponseTooLarge, format!("'{p}' is larger than {FILE_EXPORT_LIMIT} bytes")));
            }
            let bytes = std::fs::read(&path).map_err(|e| DominoError::invalid(format!("cannot read '{p}': {e}")))?;
            String::from_utf8(bytes).map_err(|_| DominoError::new(ErrorCode::InvalidDxl, format!("'{p}' is not UTF-8 encoded DXL")))
        }
    }
}

fn write_output(s: &Session, p: &str, text: &str, overwrite: bool) -> Result<()> {
    let path = PathBuf::from(p);
    s.config.filesystem.check(&path)?;
    if path.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        return Err(DominoError::invalid("output path must not contain '..'"));
    }
    if path.exists() && !overwrite {
        return Err(DominoError::invalid(format!("'{p}' already exists; pass overwrite=true to replace it")));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| DominoError::invalid(format!("cannot create '{}': {e}", parent.display())))?;
    }
    std::fs::write(&path, text.as_bytes()).map_err(|e| DominoError::invalid(format!("cannot write '{p}': {e}")))
}

/// DXL representation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DxlFormat {
    /// Designer-style DXL (`<form>`, `<view>`, `<agent>` ...): readable, rich text as markup.
    #[default]
    Dxl,
    /// `<note>` with every item, rich text as base64 item data: the most faithful form.
    Raw,
}

impl DxlFormat {
    fn native(self) -> ExportFormat {
        match self {
            DxlFormat::Dxl => ExportFormat::Dxl,
            DxlFormat::Raw => ExportFormat::Raw,
        }
    }
}

fn export(s: &Session, note: &Note, format: DxlFormat, limit: Option<usize>) -> Result<String> {
    Exporter::new(format.native(), limit.unwrap_or(s.config.max_content_bytes))?.export_note(note)
}

/// LotusScript compiler messages found in a DXL importer log.
fn compile_messages(log: &[LogEntry]) -> Vec<LogEntry> {
    log.iter().filter(|l| l.message.to_lowercase().contains("lotusscript") || l.source.as_deref() == Some("LotusScript")).cloned().collect()
}

/// Items that are never copied back after a replace: source code, compiled object code,
/// formulas, bodies, attachments, signatures and per-save metadata. Their absence after an
/// import is either intended by the new DXL or regenerated by the importer.
fn never_preserve(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.ends_with("_o")
        || n.contains("script")
        || n.starts_with("$formula")
        || n.starts_with("$assist")
        || matches!(
            n.as_str(),
            "$body" | "$file" | "$filedata" | "$signature" | "$sealdata" | "$seal" | "$revisions" | "$updatedby" | "$title" | "$flags" | "$flagsext" | "$class"
        )
}

/// Item names (case-insensitively unique, original spelling) of an open note.
fn item_names(note: &Note) -> Vec<String> {
    let mut seen = HashSet::new();
    note.items().into_iter().filter(|i| seen.insert(i.name.to_ascii_lowercase())).map(|i| i.name).collect()
}

/// Items present before a replace and absent afterwards.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct ItemChange {
    pub unid: String,
    pub name: String,
    pub items: Vec<String>,
}

/// After a Designer-format replace, copies back items the DXL format could not carry (field
/// placeholders, $ACTIONS, $Fonts, ...) from the previous version, except those
/// [`never_preserve`] rules out. Returns (preserved, still missing).
fn preserve_items(db: &Database, old: &Note, new_entry: &DesignEntry, preserve: bool) -> Result<(Vec<String>, Vec<String>)> {
    let new = open_full(db, new_entry)?;
    let have: HashSet<String> = item_names(&new).iter().map(|n| n.to_ascii_lowercase()).collect();
    let missing: Vec<String> = item_names(old).into_iter().filter(|n| !have.contains(&n.to_ascii_lowercase())).collect();
    if !preserve {
        return Ok((Vec::new(), missing));
    }
    let (keep, gone): (Vec<String>, Vec<String>) = missing.into_iter().partition(|n| !never_preserve(n));
    if keep.is_empty() {
        return Ok((keep, gone));
    }
    let wanted: HashSet<String> = keep.iter().map(|n| n.to_ascii_lowercase()).collect();
    for it in old.items() {
        if wanted.contains(&it.name.to_ascii_lowercase()) {
            new.copy_item_from(&it)?;
        }
    }
    new.update(0)?;
    Ok((keep, gone))
}

/// Re-creates a note under `unid` from a freshly imported note (`temp_id`), then removes the
/// temporary note without a deletion stub. When a deletion stub for `unid` exists, the new
/// note continues its sequence so it supersedes the stub.
/// Items the native DXL importer writes itself even when the DXL already carries them.
const IMPORTER_STAMPED: [&str; 2] = ["$DesignerBuild", "$DesignerVersion"];

/// Repairs artifacts the native DXL importer leaves on design notes (verified on 14.5.1):
/// - duplicate `$DesignerBuild`/`$DesignerVersion` items: the importer adds an unsigned copy
///   next to the one in the DXL, so every round trip adds one and NSFNoteSign then fails with
///   "inconsistent field signatures". The first value (the importer's, i.e. the current build)
///   is kept, flagged for signing;
/// - items whose name contains a NUL byte (imported formula agents get an empty
///   `$AssistAction_Ex\0`): a signature over them never verifies ("Note item not found").
///
/// Returns whether the note changed; the caller saves it.
pub(crate) fn repair_import_artifacts(note: &Note) -> Result<bool> {
    let mut changed = false;
    for name in IMPORTER_STAMPED {
        let items = note.items_named(name);
        if items.len() < 2 {
            continue;
        }
        let keep = &items[0];
        let (value, dtype, flags) = (keep.raw(), keep.data_type, keep.flags | domino_sys::ITEM_SIGN as u16);
        note.replace_raw(name, flags, dtype, &value)?;
        changed = true;
    }
    let mut malformed: Vec<String> = note.items().into_iter().map(|i| i.name).filter(|n| n.contains('\0')).collect();
    malformed.dedup();
    for name in malformed {
        if note.delete_items(&name)? > 0 {
            changed = true;
        }
    }
    Ok(changed)
}

/// Opens an imported element, repairs importer artifacts and saves it if needed.
fn tidy_imported(db: &Database, e: &DesignEntry) -> Result<bool> {
    let note = open_full(db, e)?;
    let changed = repair_import_artifacts(&note)?;
    if changed {
        note.update(0)?;
    }
    Ok(changed)
}

pub(crate) fn recreate_with_unid(db: &Database, temp_id: u32, unid: &str) -> Result<DesignEntry> {
    let mut u = parse_unid(unid).ok_or_else(|| DominoError::internal("bad unid"))?;
    let (mut nid, mut oid, mut modt, mut class) = (0u32, domino_sys::ORIGINATORID::default(), domino_sys::TIMEDATE::default(), 0u16);
    // SAFETY: valid db handle and output pointers.
    let st = unsafe { crate::runtime::api().NSFDbGetNoteInfoByUNID(db.handle(), &mut u, &mut nid, &mut oid, &mut modt, &mut class) };
    let temp = Note::open(db, &NoteRef::Id(temp_id), domino_sys::OPEN_RAW_MIME)?;
    let mut new_oid = match domino_sys::err(st) as u32 {
        0 => return Err(DominoError::internal(format!("a note with UNID {unid} already exists"))),
        domino_sys::ERR_NOTE_DELETED => {
            oid.Sequence += 1;
            oid
        }
        domino_sys::ERR_NOT_FOUND => {
            let mut o = temp.oid();
            o.Sequence = 1;
            o
        }
        _ => return Err(DominoError::native(st, format!("cannot look up UNID {unid}"))),
    };
    new_oid.File = u.File;
    new_oid.Note = u.Note;
    let copy = temp.copy()?;
    copy.set_note_id(0);
    copy.set_oid(new_oid);
    copy.update(0)?;
    drop(copy);
    drop(temp);
    // SAFETY: valid db handle; the temporary note was created by this operation.
    let st = unsafe { crate::runtime::api().NSFNoteDeleteExtended(db.handle(), temp_id, domino_sys::UPDATE_NOSTUB) };
    if st != 0 {
        tracing::warn!(status = st, "could not remove temporary note after re-creating {unid}");
    }
    reread(db, unid)
}

/// Result of [`import_at_unid`].
pub(crate) struct UnidImport {
    pub entry: DesignEntry,
    pub log: Vec<LogEntry>,
    pub compile_messages: Vec<LogEntry>,
    /// Items copied back from the previous version (see [`preserve_items`]).
    pub preserved: Vec<String>,
    pub warnings: Vec<String>,
    pub snapshot_id: Option<String>,
}

/// Items an element keeps across [`import_at_unid`]: its edit history.
fn keeps_history(name: &str) -> bool {
    name.eq_ignore_ascii_case("$Revisions") || name.eq_ignore_ascii_case("$UpdatedBy")
}

/// Imports the DXL of one design element onto exactly the element with `unid`. The native
/// importer matches design elements by name (several elements may share one) and gives the
/// ones it creates a new UNID, so the DXL is imported as a new note whose items then replace
/// those of the element with `unid`; when no such element exists, the note is re-created under
/// `unid`. The temporary note is deleted without a deletion stub. `preserve` copies back items
/// a Designer-format DXL cannot carry from the previous version.
#[allow(clippy::too_many_arguments)]
pub(crate) fn import_at_unid(s: &Session, db: &Database, path: &str, unid: &str, text: &str, compile: bool, snapshot: Option<bool>, preserve: bool, reason: &str) -> Result<UnidImport> {
    let elements = dxl::elements(text)?;
    let design = elements.iter().filter(|e| e.kind == "design").count();
    if design != 1 {
        return Err(DominoError::new(ErrorCode::InvalidDxl, format!("expected exactly one design element, found {design}")));
    }
    let mut warnings = Vec::new();
    if elements.len() > 1 {
        warnings.push("ignored non-design content in the DXL".to_string());
    }
    let existing = reread(db, unid).ok();
    let snapshot_id = maybe_snapshot(s, db, path, existing.as_slice(), reason, snapshot)?;
    let importer = Importer::new(&ImportOptions {
        design: ImportMode::Create,
        documents: ImportMode::Ignore,
        acl: ImportMode::Ignore,
        replace_db_properties: false,
        replica_required: false,
        compile_lotusscript: compile,
    })?;
    let r = importer.import(db, text.as_bytes())?;
    let compile_messages = compile_messages(&r.log);
    let temp_id = match r.note_ids.as_slice() {
        [id] => *id,
        [] => return Err(DominoError::new(ErrorCode::InvalidDxl, "the native importer imported nothing").with_details(serde_json::json!({ "log": r.log }))),
        ids => {
            return Err(DominoError::new(ErrorCode::OutcomeUnknown, format!("the native importer created {} notes for one element", ids.len()))
                .with_details(serde_json::json!({ "note_ids": ids.iter().map(|i| crate::util::note_id_hex(*i)).collect::<Vec<_>>() })));
        }
    };
    let temp = Note::open(db, &NoteRef::Id(temp_id), domino_sys::OPEN_RAW_MIME)?;
    if temp.class() as u32 & domino_sys::NOTE_CLASS_DOCUMENT != 0 {
        return Err(DominoError::new(ErrorCode::OutcomeUnknown, format!("the importer created document note {} although documents were set to be ignored", crate::util::note_id_hex(temp_id))));
    }
    if repair_import_artifacts(&temp)? {
        temp.update(0)?;
    }
    let mut preserved = Vec::new();
    let entry = match &existing {
        None => {
            drop(temp);
            recreate_with_unid(db, temp_id, unid)?
        }
        Some(ex) => {
            let old = open_full(db, ex)?;
            let target = open_full(db, ex)?;
            for name in item_names(&target) {
                if !keeps_history(&name) {
                    target.delete_items(&name)?;
                }
            }
            for it in temp.items() {
                if !keeps_history(&it.name) {
                    target.copy_item_from(&it)?;
                }
            }
            target.update(0)?;
            drop(target);
            drop(temp);
            // SAFETY: valid db handle; the temporary note was created by this operation.
            let st = unsafe { crate::runtime::api().NSFNoteDeleteExtended(db.handle(), temp_id, domino_sys::UPDATE_NOSTUB) };
            if st != 0 {
                warnings.push(format!("could not remove the temporary note {} (a duplicate of the element)", crate::util::note_id_hex(temp_id)));
            }
            let mut e = reread(db, unid)?;
            if preserve {
                let (kept, _) = preserve_items(db, &old, &e, true)?;
                if !kept.is_empty() {
                    e = reread(db, unid)?;
                    preserved = kept;
                }
            }
            if let Some(w) = element::signature_warning(&e.name, &element::signature(&old), &element::signature(&open_full(db, &e)?)) {
                warnings.push(w);
            }
            e
        }
    };
    Ok(UnidImport { entry, log: r.log, compile_messages, preserved, warnings, snapshot_id })
}

// ---------------------------------------------------------------------------------------------
// design_list
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListArgs {
    pub database_path: String,
    /// Restrict to these design types (default: all).
    #[serde(default)]
    pub design_types: Vec<DesignType>,
    /// Case-insensitive substring filter on name and aliases.
    pub name_contains: Option<String>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ListResult {
    pub count: usize,
    pub by_type: BTreeMap<String, usize>,
    /// Elements left out by default (XPages/custom control `.properties` bundles); request them
    /// with design_types: ["xsp_properties"].
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub omitted: BTreeMap<String, usize>,
    pub elements: Vec<DesignEntry>,
}

pub fn list(s: &mut Session, a: ListArgs) -> Result<ListResult> {
    s.with_db(&a.database_path, Access::Read, |_, db| {
        let mut elements = element::enumerate(db, &a.design_types)?;
        let mut omitted = BTreeMap::new();
        if !a.design_types.contains(&DesignType::XspProperties) {
            let before = elements.len();
            elements.retain(|e| e.design_type != DesignType::XspProperties);
            if before > elements.len() {
                omitted.insert(DesignType::XspProperties.as_str().to_string(), before - elements.len());
            }
        }
        if let Some(f) = a.name_contains.as_deref().map(str::to_lowercase).filter(|f| !f.is_empty()) {
            elements.retain(|e| e.name.to_lowercase().contains(&f) || e.aliases.iter().any(|x| x.to_lowercase().contains(&f)));
        }
        let mut by_type = BTreeMap::new();
        for e in &elements {
            *by_type.entry(e.design_type.as_str().to_string()).or_insert(0) += 1;
        }
        Ok(ListResult { count: elements.len(), by_type, omitted, elements })
    })
}

// ---------------------------------------------------------------------------------------------
// design_get
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GetArgs {
    pub database_path: String,
    pub design_type: Option<DesignType>,
    /// Name or alias.
    pub name: Option<String>,
    pub unid: Option<String>,
    pub note_id: Option<String>,
    /// Include the list of native items with types, flags and sizes (default true).
    #[serde(default = "yes")]
    pub include_items: bool,
    /// Also return the element as DXL in this format.
    pub dxl: Option<DxlFormat>,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ItemSummary {
    pub name: String,
    #[serde(rename = "type")]
    pub native_type: String,
    pub flags: Vec<String>,
    pub size: usize,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct GetResult {
    #[serde(flatten)]
    pub element: DesignEntry,
    pub signature: SignatureInfo,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub items: Option<Vec<ItemSummary>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dxl: Option<String>,
    pub capabilities: DesignCapability,
}

pub fn item_summaries(note: &Note) -> Vec<ItemSummary> {
    note.items()
        .iter()
        .map(|i| ItemSummary { name: i.name.clone(), native_type: item::type_name(i.data_type).to_string(), flags: i.flag_names(), size: i.size() })
        .collect()
}

pub fn get(s: &mut Session, a: GetArgs) -> Result<GetResult> {
    s.with_db(&a.database_path, Access::Read, |s, db| {
        let e = element::resolve(db, &selector(a.design_type, &a.name, &a.unid, &a.note_id))?;
        let note = open_full(db, &e)?;
        let dxl = a.dxl.map(|f| export(s, &note, f, None)).transpose()?;
        Ok(GetResult {
            signature: element::signature(&note),
            items: a.include_items.then(|| item_summaries(&note)),
            dxl,
            capabilities: capability::capability(e.design_type),
            element: e,
        })
    })
}

// ---------------------------------------------------------------------------------------------
// design_export_dxl
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExportArgs {
    pub database_path: String,
    pub design_type: Option<DesignType>,
    pub name: Option<String>,
    pub unid: Option<String>,
    pub note_id: Option<String>,
    #[serde(default)]
    pub format: DxlFormat,
    /// Write the DXL to this absolute local file instead of returning it (subject to
    /// `filesystem.allowed_dirs`).
    pub output_path: Option<String>,
    /// Replace an existing output file (default false).
    #[serde(default)]
    pub overwrite: bool,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ExportResult {
    pub element: DesignEntry,
    pub format: DxlFormat,
    pub bytes: usize,
    pub sha256: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dxl: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_path: Option<String>,
}

pub fn export_dxl(s: &mut Session, a: ExportArgs) -> Result<ExportResult> {
    s.with_db(&a.database_path, Access::Read, |s, db| {
        let e = element::resolve(db, &selector(a.design_type, &a.name, &a.unid, &a.note_id))?;
        let note = open_full(db, &e)?;
        let limit = a.output_path.as_ref().map(|_| FILE_EXPORT_LIMIT.max(s.config.max_content_bytes));
        let text = export(s, &note, a.format, limit)?;
        let sha256 = snapshot::sha256_hex(text.as_bytes());
        let bytes = text.len();
        if let Some(p) = &a.output_path {
            write_output(s, p, &text, a.overwrite)?;
            return Ok(ExportResult { element: e, format: a.format, bytes, sha256, dxl: None, output_path: Some(p.clone()) });
        }
        Ok(ExportResult { element: e, format: a.format, bytes, sha256, dxl: Some(text), output_path: None })
    })
}

// ---------------------------------------------------------------------------------------------
// design_import_dxl / design_create / design_update
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ImportModeArg {
    /// Replace elements whose UNID exists in the database, create the others (default).
    #[default]
    ReplaceOrCreate,
    /// Only replace existing elements (matched by UNID); never create.
    ReplaceOnly,
    /// Always create new elements.
    Create,
}

impl ImportModeArg {
    fn native(self) -> ImportMode {
        match self {
            ImportModeArg::ReplaceOrCreate => ImportMode::ReplaceElseCreate,
            ImportModeArg::ReplaceOnly => ImportMode::ReplaceElseIgnore,
            ImportModeArg::Create => ImportMode::Create,
        }
    }
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImportArgs {
    pub database_path: String,
    /// DXL text containing design elements (a single element or a `<database>` root).
    pub dxl: Option<String>,
    /// Absolute path of a local DXL file (alternative to `dxl`).
    pub input_path: Option<String>,
    #[serde(default)]
    pub mode: ImportModeArg,
    /// Let the native importer compile imported LotusScript (default true).
    #[serde(default = "yes")]
    pub compile_lotusscript: bool,
    /// Only analyze the DXL and report what would be created or replaced.
    #[serde(default)]
    pub dry_run: bool,
    /// Snapshot elements that will be replaced (default: `snapshots.enabled`).
    pub snapshot: Option<bool>,
    /// After replacing an element with Designer-format DXL, copy back items the DXL could not
    /// carry (field placeholders, $ACTIONS, $Fonts, ...). Default: true for Designer-format
    /// elements, false for raw `<note>` DXL (which lists every item). Source code, compiled
    /// code, formulas, bodies, attachments and signatures are never copied back.
    pub preserve_missing_items: Option<bool>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct PlannedElement {
    #[serde(flatten)]
    pub element: DxlElement,
    /// create, replace, replace_by_name (the UNID is not in the database, so the native importer
    /// replaces the element of the same name), skip (not imported: documents/ACL/properties) or
    /// ignore (replace_only with no matching element).
    pub action: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub existing: Option<DesignEntry>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ImportResult {
    pub dry_run: bool,
    pub plan: Vec<PlannedElement>,
    pub created: Vec<DesignEntry>,
    pub replaced: Vec<DesignEntry>,
    /// Messages from the native importer log (warnings and errors).
    pub log: Vec<LogEntry>,
    /// LotusScript compiler messages reported by the importer.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub compile_messages: Vec<LogEntry>,
    /// Items the DXL format could not carry that were copied back from the previous version.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub preserved_items: Vec<ItemChange>,
    /// Items of replaced elements that no longer exist after the import.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub removed_items: Vec<ItemChange>,
    pub warnings: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot_id: Option<String>,
}

fn plan(db: &Database, elements: Vec<DxlElement>, mode: ImportModeArg) -> Result<Vec<PlannedElement>> {
    let design = element::enumerate(db, &[])?;
    Ok(elements
        .into_iter()
        .map(|el| {
            if el.kind != "design" {
                return PlannedElement { element: el, action: "skip".into(), existing: None };
            }
            let existing = el.unid.as_deref().and_then(|u| reread(db, u).ok());
            // Without a UNID match the native importer replaces an element of the same name.
            let by_name = || {
                el.name.as_deref().and_then(|n| design.iter().find(|e| e.name.eq_ignore_ascii_case(n) || e.aliases.iter().any(|a| a.eq_ignore_ascii_case(n))).cloned())
            };
            let (action, existing) = match (mode, existing) {
                (ImportModeArg::Create, _) => ("create", None),
                (_, Some(e)) => ("replace", Some(e)),
                (mode, None) => match by_name() {
                    Some(e) => ("replace_by_name", Some(e)),
                    None if mode == ImportModeArg::ReplaceOnly => ("ignore", None),
                    None => ("create", None),
                },
            };
            PlannedElement { element: el, action: action.into(), existing }
        })
        .collect())
}

/// Imports design DXL with documents, ACL and database properties explicitly ignored, then
/// verifies every imported note.
pub(crate) fn import_design(
    s: &Session,
    db: &Database,
    path: &str,
    text: &str,
    mode: ImportModeArg,
    compile: bool,
    snapshot: Option<bool>,
    preserve: Option<bool>,
    reason: &str,
) -> Result<ImportResult> {
    let elements = dxl::elements(text)?;
    let plan = plan(db, elements, mode)?;
    let mut warnings = Vec::new();
    let skipped: Vec<&str> = plan.iter().filter(|p| p.action == "skip").map(|p| p.element.tag.as_str()).collect();
    if !skipped.is_empty() {
        warnings.push(format!("ignored non-design content: {}", skipped.join(", ")));
    }
    if !plan.iter().any(|p| p.element.kind == "design") {
        return Err(DominoError::new(ErrorCode::InvalidDxl, "the DXL contains no design elements"));
    }
    let to_replace: Vec<DesignEntry> = plan.iter().filter(|p| p.action == "replace").filter_map(|p| p.existing.clone()).collect();
    // When the DXL's UNID is not in the database, the native importer (except in create mode)
    // falls back to replacing an element of the same name. Same-named elements are snapshotted
    // as well, and replacements are recognized afterwards by note ID.
    let existing_design = element::enumerate(db, &[])?;
    let mut to_snapshot = to_replace.clone();
    for e in plan.iter().filter(|p| p.action == "replace_by_name").filter_map(|p| p.existing.as_ref()) {
        if !to_snapshot.iter().any(|x| x.unid == e.unid) {
            to_snapshot.push(e.clone());
        }
    }
    let existing_ids: HashSet<String> = existing_design.iter().map(|e| e.note_id.clone()).collect();
    let snapshot_id = maybe_snapshot(s, db, path, &to_snapshot, reason, snapshot)?;
    let before: HashSet<String> = to_replace.iter().map(|e| e.unid.clone()).collect();
    // Keep the previous versions open (in-memory copies) to compare and preserve items.
    // Designer-format elements default to preservation; raw `<note>` DXL states every item.
    let mut old_notes: Vec<(String, Note, bool)> = Vec::new();
    for p in plan.iter().filter(|p| p.action == "replace") {
        if let Some(e) = &p.existing {
            let keep = preserve.unwrap_or(p.element.tag != "note");
            old_notes.push((e.unid.clone(), open_full(db, e)?, keep));
        }
    }

    let importer = Importer::new(&ImportOptions {
        design: mode.native(),
        documents: ImportMode::Ignore,
        acl: ImportMode::Ignore,
        replace_db_properties: false,
        replica_required: false,
        compile_lotusscript: compile,
    })?;
    let r = importer.import(db, text.as_bytes()).map_err(|e| match &snapshot_id {
        Some(id) => {
            let mut d = e.details.clone().unwrap_or_else(|| serde_json::json!({}));
            d["snapshot_id"] = serde_json::json!(id);
            e.with_details(d)
        }
        None => e,
    })?;

    let mut created = Vec::new();
    let mut replaced = Vec::new();
    for id in &r.note_ids {
        let note = Note::open(db, &NoteRef::Id(*id), domino_sys::OPEN_SUMMARY)?;
        if note.class() as u32 & domino_sys::NOTE_CLASS_DOCUMENT != 0 {
            warnings.push(format!("the importer reported document note {} although documents were set to be ignored", crate::util::note_id_hex(*id)));
            continue;
        }
        let e = element::entry(&note);
        if before.contains(&e.unid) {
            replaced.push(e);
        } else if existing_ids.contains(&e.note_id) {
            warnings.push(format!(
                "the native importer replaced existing {} '{}' ({}) by name because the DXL's UNID is not in the database{}",
                e.design_type,
                e.name,
                e.unid,
                if snapshot_id.is_some() { "; it is in the snapshot" } else { "" }
            ));
            replaced.push(e);
        } else {
            created.push(e);
        }
    }
    for e in created.iter_mut().chain(replaced.iter_mut()) {
        if tidy_imported(db, e)? {
            *e = reread(db, &e.unid)?;
        }
    }
    let mut preserved_items = Vec::new();
    let mut removed_items = Vec::new();
    for e in replaced.iter_mut() {
        let Some((_, old, keep)) = old_notes.iter().find(|(u, _, _)| *u == e.unid) else { continue };
        let (kept, gone) = preserve_items(db, old, e, *keep)?;
        if !kept.is_empty() {
            *e = reread(db, &e.unid)?;
            preserved_items.push(ItemChange { unid: e.unid.clone(), name: e.name.clone(), items: kept });
        }
        if let Some(w) = element::signature_warning(&e.name, &element::signature(old), &element::signature(&open_full(db, e)?)) {
            warnings.push(w);
        }
        if !gone.is_empty() {
            removed_items.push(ItemChange { unid: e.unid.clone(), name: e.name.clone(), items: gone });
        }
    }
    if r.note_ids.is_empty() {
        let msg = match mode {
            ImportModeArg::ReplaceOnly => "nothing was imported: no element in the DXL matches an existing element by UNID",
            _ => "the native importer reported success but imported no design elements",
        };
        if mode == ImportModeArg::ReplaceOnly {
            warnings.push(msg.into());
        } else {
            return Err(DominoError::new(ErrorCode::InvalidDxl, msg).with_details(serde_json::json!({ "dxl_log": r.log })));
        }
    }
    Ok(ImportResult {
        dry_run: false,
        plan,
        compile_messages: if compile { compile_messages(&r.log) } else { Vec::new() },
        created,
        replaced,
        log: r.log,
        preserved_items,
        removed_items,
        warnings,
        snapshot_id,
    })
}

pub fn import_dxl(s: &mut Session, a: ImportArgs) -> Result<ImportResult> {
    let text = read_input(s, &a.dxl, &a.input_path)?;
    let access = if a.dry_run { Access::Read } else { Access::Write };
    s.with_db(&a.database_path, access, |s, db| {
        if a.dry_run {
            let plan = plan(db, dxl::elements(&text)?, a.mode)?;
            return Ok(ImportResult {
                dry_run: true,
                plan,
                created: vec![],
                replaced: vec![],
                log: vec![],
                compile_messages: vec![],
                preserved_items: vec![],
                removed_items: vec![],
                warnings: vec![],
                snapshot_id: None,
            });
        }
        import_design(s, db, &a.database_path, &text, a.mode, a.compile_lotusscript, a.snapshot, a.preserve_missing_items, "before design_import_dxl")
    })
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateArgs {
    pub database_path: String,
    /// Expected design type of the new element; the import is verified against it.
    pub design_type: DesignType,
    /// DXL of exactly one design element.
    pub dxl: Option<String>,
    pub input_path: Option<String>,
    /// Keep the UNID from the DXL (default false: the element gets a new identity).
    #[serde(default)]
    pub keep_unid: bool,
    #[serde(default = "yes")]
    pub compile_lotusscript: bool,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct WriteResult {
    pub element: DesignEntry,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_revision: Option<String>,
    pub signature: SignatureInfo,
    pub log: Vec<LogEntry>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub compile_messages: Vec<LogEntry>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub preserved_items: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub removed_items: Vec<String>,
    pub warnings: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot_id: Option<String>,
}

fn single_design(text: &str) -> Result<DxlElement> {
    let els = dxl::elements(text)?;
    let designs: Vec<_> = els.iter().filter(|e| e.kind == "design").collect();
    if els.len() != 1 || designs.len() != 1 {
        return Err(DominoError::new(ErrorCode::InvalidDxl, "expected DXL with exactly one design element"));
    }
    Ok(els.into_iter().next().unwrap())
}

pub fn create(s: &mut Session, a: CreateArgs) -> Result<WriteResult> {
    let text = read_input(s, &a.dxl, &a.input_path)?;
    single_design(&text)?;
    let text = if a.keep_unid { text } else { dxl::set_identity(&text, None)? };
    s.with_db(&a.database_path, Access::Write, |s, db| {
        let r = import_design(s, db, &a.database_path, &text, ImportModeArg::Create, a.compile_lotusscript, Some(false), None, "design_create")?;
        let mut all: Vec<DesignEntry> = r.created.into_iter().chain(r.replaced).collect();
        if all.len() != 1 {
            return Err(DominoError::new(ErrorCode::InvalidDxl, format!("expected one imported design element, the importer reported {}", all.len())));
        }
        let e = all.remove(0);
        let mut warnings = r.warnings;
        if e.design_type != a.design_type {
            warnings.push(format!("the imported element was classified as {}, not {}", e.design_type, a.design_type));
        }
        let note = open_full(db, &e)?;
        Ok(WriteResult {
            signature: element::signature(&note),
            element: e,
            previous_revision: None,
            log: r.log,
            compile_messages: r.compile_messages,
            preserved_items: vec![],
            removed_items: vec![],
            warnings,
            snapshot_id: None,
        })
    })
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateArgs {
    pub database_path: String,
    pub design_type: Option<DesignType>,
    pub name: Option<String>,
    pub unid: Option<String>,
    pub note_id: Option<String>,
    /// Complete replacement DXL for the element (one design element). Its UNID is set to the
    /// target's, so only the selected element can be replaced. Items not present in the DXL
    /// are not kept: export with format `raw` for a lossless starting point.
    pub dxl: Option<String>,
    pub input_path: Option<String>,
    /// Fail with REVISION_CONFLICT unless the element still has this revision.
    pub expected_revision: Option<String>,
    #[serde(default = "yes")]
    pub compile_lotusscript: bool,
    pub snapshot: Option<bool>,
    /// See design_import_dxl (default true for Designer-format DXL, false for raw).
    pub preserve_missing_items: Option<bool>,
}

pub fn update(s: &mut Session, a: UpdateArgs) -> Result<WriteResult> {
    let text = read_input(s, &a.dxl, &a.input_path)?;
    single_design(&text)?;
    s.with_db(&a.database_path, Access::Write, |s, db| {
        let target = element::resolve(db, &selector(a.design_type, &a.name, &a.unid, &a.note_id))?;
        check_revision(&target, a.expected_revision.as_deref())?;
        let text = dxl::set_identity(&text, Some(&target.unid))?;
        let r = import_design(s, db, &a.database_path, &text, ImportModeArg::ReplaceOnly, a.compile_lotusscript, a.snapshot, a.preserve_missing_items, "before design_update")?;
        let mut warnings = r.warnings;
        let e = reread(db, &target.unid)?;
        if r.replaced.is_empty() || e.revision == target.revision {
            return Err(DominoError::new(ErrorCode::InvalidDxl, "the importer did not replace the element (revision unchanged)")
                .with_details(serde_json::json!({ "dxl_log": r.log, "snapshot_id": r.snapshot_id })));
        }
        if e.design_type != target.design_type {
            warnings.push(format!("the element changed type from {} to {}", target.design_type, e.design_type));
        }
        if e.note_id != target.note_id {
            warnings.push(format!("the native importer stored the element under a new note ID ({} -> {})", target.note_id, e.note_id));
        }
        let note = open_full(db, &e)?;
        Ok(WriteResult {
            signature: element::signature(&note),
            element: e,
            previous_revision: Some(target.revision),
            log: r.log,
            compile_messages: r.compile_messages,
            preserved_items: r.preserved_items.into_iter().flat_map(|c| c.items).collect(),
            removed_items: r.removed_items.into_iter().flat_map(|c| c.items).collect(),
            warnings,
            snapshot_id: r.snapshot_id,
        })
    })
}

// ---------------------------------------------------------------------------------------------
// design_delete
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeleteArgs {
    pub database_path: String,
    pub design_type: Option<DesignType>,
    pub name: Option<String>,
    pub unid: Option<String>,
    pub note_id: Option<String>,
    pub expected_revision: Option<String>,
    /// Snapshot the element first so it can be restored (default: `snapshots.enabled`).
    pub snapshot: Option<bool>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct DeleteResult {
    pub deleted: DesignEntry,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot_id: Option<String>,
}

pub fn delete(s: &mut Session, a: DeleteArgs) -> Result<DeleteResult> {
    s.with_db(&a.database_path, Access::Write, |s, db| {
        let e = element::resolve(db, &selector(a.design_type, &a.name, &a.unid, &a.note_id))?;
        check_revision(&e, a.expected_revision.as_deref())?;
        if matches!(e.design_type, DesignType::DatabaseIcon) {
            return Err(DominoError::unsupported("the database icon note cannot be deleted"));
        }
        let snapshot_id = maybe_snapshot(s, db, &a.database_path, std::slice::from_ref(&e), "before design_delete", a.snapshot)?;
        // SAFETY: valid db handle and NoteID.
        let st = unsafe { crate::runtime::api().NSFNoteDelete(db.handle(), note_id(&e)?, 0) };
        if st != 0 {
            let err = DominoError::native(st, format!("cannot delete {} '{}'", e.design_type, e.name));
            return Err(if err.code == ErrorCode::ServerUnavailable { err.with_code(ErrorCode::OutcomeUnknown) } else { err });
        }
        if reread(db, &e.unid).is_ok() {
            return Err(DominoError::internal("the element still exists after deletion"));
        }
        Ok(DeleteResult { deleted: e, snapshot_id })
    })
}

// ---------------------------------------------------------------------------------------------
// design_rename
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RenameArgs {
    pub database_path: String,
    pub design_type: Option<DesignType>,
    pub name: Option<String>,
    pub unid: Option<String>,
    pub note_id: Option<String>,
    pub new_name: String,
    /// New aliases; omit to keep the current ones, `[]` to remove them.
    pub aliases: Option<Vec<String>>,
    pub expected_revision: Option<String>,
    pub snapshot: Option<bool>,
}

/// Refuses a name already used (as name or alias) by another element of the same type.
fn ensure_name_free(db: &Database, t: DesignType, name: &str, except_unid: Option<&str>) -> Result<()> {
    let clash: Vec<DesignEntry> = element::enumerate(db, &[t])?
        .into_iter()
        .filter(|x| Some(x.unid.as_str()) != except_unid && (x.name.eq_ignore_ascii_case(name) || x.aliases.iter().any(|al| al.eq_ignore_ascii_case(name))))
        .collect();
    if clash.is_empty() {
        return Ok(());
    }
    Err(DominoError::new(ErrorCode::AmbiguousDesignName, format!("another {t} is already named '{name}'"))
        .with_details(serde_json::json!({ "existing": clash.iter().map(|c| serde_json::json!({"name": c.name, "unid": c.unid})).collect::<Vec<_>>() })))
}

fn write_title(note: &Note, name: &str, aliases: &[String]) -> Result<()> {
    let existing = note.items_named("$TITLE").into_iter().next();
    let flags = existing.as_ref().map(|i| i.flags).unwrap_or(domino_sys::ITEM_SUMMARY as u16);
    let was_list = existing.as_ref().map(|i| i.decode(note.handle()).as_list().len() > 1).unwrap_or(false);
    let value = if was_list {
        item::ItemValue::TextList { value: std::iter::once(name.to_string()).chain(aliases.iter().cloned()).collect() }
    } else {
        item::ItemValue::Text { value: std::iter::once(name).chain(aliases.iter().map(String::as_str)).collect::<Vec<_>>().join("|") }
    };
    note.set_value("$TITLE", &value, flags)
}

pub fn rename(s: &mut Session, a: RenameArgs) -> Result<WriteResult> {
    let new_name = a.new_name.trim().to_string();
    if new_name.is_empty() || new_name.contains('|') {
        return Err(DominoError::invalid("new_name must be non-empty and must not contain '|'"));
    }
    if a.aliases.as_ref().is_some_and(|al| al.iter().any(|x| x.contains('|') || x.trim().is_empty())) {
        return Err(DominoError::invalid("aliases must be non-empty and must not contain '|'"));
    }
    s.with_db(&a.database_path, Access::Write, |s, db| {
        let e = element::resolve(db, &selector(a.design_type, &a.name, &a.unid, &a.note_id))?;
        check_revision(&e, a.expected_revision.as_deref())?;
        if matches!(e.design_type, DesignType::AboutDocument | DesignType::UsingDocument | DesignType::DatabaseIcon) {
            return Err(DominoError::unsupported(format!("{} notes have no name", e.design_type)));
        }
        let aliases = a.aliases.clone().unwrap_or_else(|| e.aliases.clone());
        ensure_name_free(db, e.design_type, &new_name, Some(&e.unid))?;
        let snapshot_id = maybe_snapshot(s, db, &a.database_path, std::slice::from_ref(&e), "before design_rename", a.snapshot)?;
        let note = open_full(db, &e)?;
        let before_sig = element::signature(&note);
        write_title(&note, &new_name, &aliases)?;
        let mut warnings = Vec::new();
        // File-based elements also carry their name in $FileNames.
        if let Some(fname) = note.get_text("$FileNames", "|") {
            if fname.eq_ignore_ascii_case(&e.name) {
                let flags = note.items_named("$FileNames").first().map(|i| i.flags).unwrap_or(domino_sys::ITEM_SUMMARY as u16);
                note.set_value("$FileNames", &item::ItemValue::Text { value: new_name.clone() }, flags)?;
            } else {
                warnings.push(format!("$FileNames ('{fname}') did not match the old name and was left unchanged"));
            }
        }
        if matches!(e.design_type, DesignType::Xpage | DesignType::CustomControl) {
            warnings.push("XPages compiled classes are generated from the element name; the renamed element needs a rebuild in an XPages-capable build before it runs".into());
        }
        note.update(0).map_err(|err| if err.code == ErrorCode::ServerUnavailable { err.with_code(ErrorCode::OutcomeUnknown) } else { err })?;
        let after = reread(db, &e.unid)?;
        let full = open_full(db, &after)?;
        let sig = element::signature(&full);
        if before_sig.valid && !sig.valid {
            warnings.push("the element was signed; renaming invalidated the signature (sign it again with design_sign)".into());
        }
        Ok(WriteResult {
            element: after,
            previous_revision: Some(e.revision),
            signature: sig,
            log: vec![],
            compile_messages: vec![],
            preserved_items: vec![],
            removed_items: vec![],
            warnings,
            snapshot_id,
        })
    })
}

// ---------------------------------------------------------------------------------------------
// design_copy
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CopyArgs {
    pub database_path: String,
    pub design_type: Option<DesignType>,
    pub name: Option<String>,
    pub unid: Option<String>,
    pub note_id: Option<String>,
    /// Target database (default: the source database).
    pub target_database_path: Option<String>,
    /// Name of the copy (default: same name in another database, `Copy of <name>` in the same).
    pub new_name: Option<String>,
    /// Aliases of the copy (default: none when copying within a database, the originals otherwise).
    pub aliases: Option<Vec<String>>,
}

pub fn copy(s: &mut Session, a: CopyArgs) -> Result<WriteResult> {
    let target_path = a.target_database_path.clone().unwrap_or_else(|| a.database_path.clone());
    let same_db = crate::database_path::DatabasePath::parse(&target_path)?.cache_key() == crate::database_path::DatabasePath::parse(&a.database_path)?.cache_key();
    let (source, raw) = s.with_db(&a.database_path, Access::Read, |s, db| {
        let e = element::resolve(db, &selector(a.design_type, &a.name, &a.unid, &a.note_id))?;
        let note = open_full(db, &e)?;
        let raw = export(s, &note, DxlFormat::Raw, Some(FILE_EXPORT_LIMIT))?;
        Ok((e, raw))
    })?;
    if matches!(source.design_type, DesignType::AboutDocument | DesignType::UsingDocument | DesignType::DatabaseIcon) {
        return Err(DominoError::unsupported(format!("{} notes are single-instance and cannot be copied", source.design_type)));
    }
    let text = dxl::set_identity(&raw, None)?;
    let new_name = a.new_name.clone().unwrap_or_else(|| if same_db { format!("Copy of {}", source.name) } else { source.name.clone() });
    let aliases = a.aliases.clone().unwrap_or_else(|| if same_db { vec![] } else { source.aliases.clone() });
    s.with_db(&target_path, Access::Write, |s, db| {
        ensure_name_free(db, source.design_type, &new_name, None)?;
        let r = import_design(s, db, &target_path, &text, ImportModeArg::Create, false, Some(false), None, "design_copy")?;
        let created = r.created.into_iter().next().ok_or_else(|| DominoError::new(ErrorCode::InvalidDxl, "the importer created no element"))?;
        let mut warnings = r.warnings;
        if created.unid == source.unid && same_db {
            return Err(DominoError::internal("the copy unexpectedly kept the source UNID"));
        }
        if created.name != new_name || created.aliases != aliases {
            let note = open_full(db, &created)?;
            write_title(&note, &new_name, &aliases)?;
            if note.get_text("$FileNames", "|").is_some_and(|f| f.eq_ignore_ascii_case(&source.name)) {
                note.set_value("$FileNames", &item::ItemValue::Text { value: new_name.clone() }, domino_sys::ITEM_SUMMARY as u16)?;
            }
            note.update(0)?;
        }
        let e = reread(db, &created.unid)?;
        let note = open_full(db, &e)?;
        let sig = element::signature(&note);
        if sig.signed && !sig.valid {
            warnings.push("the copied signature no longer verifies (sign the copy with design_sign)".into());
        }
        Ok(WriteResult {
            element: e,
            previous_revision: None,
            signature: sig,
            log: r.log,
            compile_messages: vec![],
            preserved_items: vec![],
            removed_items: vec![],
            warnings,
            snapshot_id: None,
        })
    })
}

// ---------------------------------------------------------------------------------------------
// Snapshots
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SnapshotArgs {
    pub database_path: String,
    /// Elements to capture, each identified like in design_get. Omit (with `design_types`
    /// empty) to capture the entire design.
    #[serde(default)]
    pub elements: Vec<DesignSelector>,
    /// Capture all elements of these types.
    #[serde(default)]
    pub design_types: Vec<DesignType>,
    pub label: Option<String>,
}

pub fn snapshot(s: &mut Session, a: SnapshotArgs) -> Result<Manifest> {
    s.with_db(&a.database_path, Access::Read, |s, db| {
        let mut entries: Vec<DesignEntry> = Vec::new();
        for sel in &a.elements {
            entries.push(element::resolve(db, sel)?);
        }
        if !a.design_types.is_empty() || a.elements.is_empty() {
            entries.extend(element::enumerate(db, &a.design_types)?);
        }
        let mut seen = HashSet::new();
        entries.retain(|e| seen.insert(e.unid.clone()));
        Store::new(&s.config.snapshots).create(db, &a.database_path, &entries, "manual", a.label.clone())
    })
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListSnapshotsArgs {
    /// Only snapshots of this database.
    pub database_path: Option<String>,
    pub limit: Option<usize>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct SnapshotSummary {
    pub id: String,
    pub created: String,
    pub database_path: String,
    pub reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub element_count: usize,
    pub elements: Vec<String>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ListSnapshotsResult {
    pub directory: String,
    pub count: usize,
    pub snapshots: Vec<SnapshotSummary>,
}

pub fn list_snapshots(s: &mut Session, a: ListSnapshotsArgs) -> Result<ListSnapshotsResult> {
    let store = Store::new(&s.config.snapshots);
    let snapshots: Vec<SnapshotSummary> = store
        .list(a.database_path.as_deref())
        .into_iter()
        .take(a.limit.unwrap_or(50))
        .map(|m| SnapshotSummary {
            element_count: m.elements.len(),
            elements: m.elements.iter().take(20).map(|e| format!("{} {}", e.design_type, e.name)).collect(),
            id: m.id,
            created: m.created,
            database_path: m.database_path,
            reason: m.reason,
            label: m.label,
        })
        .collect();
    Ok(ListSnapshotsResult { directory: store.directory().display().to_string(), count: snapshots.len(), snapshots })
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RestoreArgs {
    pub snapshot_id: String,
    /// Target database (default: the database the snapshot was taken from).
    pub database_path: Option<String>,
    /// Restore only these UNIDs (default: every element in the snapshot).
    #[serde(default)]
    pub unids: Vec<String>,
    /// Allow restoring into a database with a different replica ID.
    #[serde(default)]
    pub allow_different_database: bool,
    /// Snapshot the current state of the affected elements first (default true).
    #[serde(default = "yes")]
    pub snapshot_current: bool,
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct RestoredElement {
    pub unid: String,
    pub name: String,
    pub design_type: DesignType,
    /// replaced, recreated, would_replace or would_recreate.
    pub action: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub element: Option<DesignEntry>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct RestoreResult {
    pub snapshot_id: String,
    pub dry_run: bool,
    pub restored: Vec<RestoredElement>,
    pub log: Vec<LogEntry>,
    pub warnings: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pre_restore_snapshot_id: Option<String>,
}

pub fn restore(s: &mut Session, a: RestoreArgs) -> Result<RestoreResult> {
    let store = Store::new(&s.config.snapshots);
    let m = store.load(&a.snapshot_id)?;
    let selected: Vec<_> = m.elements.iter().filter(|e| a.unids.is_empty() || a.unids.iter().any(|u| u.eq_ignore_ascii_case(&e.unid))).cloned().collect();
    if selected.is_empty() {
        return Err(DominoError::invalid("no snapshot elements match the requested UNIDs"));
    }
    let files: Vec<Vec<u8>> = selected.iter().map(|e| store.read_element(&m, e)).collect::<Result<_>>()?;
    let path = a.database_path.clone().unwrap_or_else(|| m.database_path.clone());
    let access = if a.dry_run { Access::Read } else { Access::Write };
    s.with_db(&path, access, |s, db| {
        let replica = db.info().map(|i| i.replica_id).unwrap_or_default();
        if !replica.eq_ignore_ascii_case(&m.replica_id) && !a.allow_different_database {
            return Err(DominoError::invalid(format!(
                "snapshot was taken from replica {} but the target is replica {replica}; pass allow_different_database=true to restore anyway",
                m.replica_id
            )));
        }
        let existing: Vec<Option<DesignEntry>> = selected.iter().map(|e| reread(db, &e.unid).ok()).collect();
        if a.dry_run {
            let restored = selected
                .iter()
                .zip(&existing)
                .map(|(e, x)| RestoredElement {
                    unid: e.unid.clone(),
                    name: e.name.clone(),
                    design_type: e.design_type,
                    action: if x.is_some() { "would_replace" } else { "would_recreate" }.into(),
                    element: x.clone(),
                })
                .collect();
            return Ok(RestoreResult { snapshot_id: m.id.clone(), dry_run: true, restored, log: vec![], warnings: vec![], pre_restore_snapshot_id: None });
        }
        let current: Vec<DesignEntry> = existing.iter().flatten().cloned().collect();
        let pre = if a.snapshot_current { maybe_snapshot(s, db, &path, &current, &format!("before restoring {}", m.id), Some(true))? } else { None };
        let importer = Importer::new(&ImportOptions {
            design: ImportMode::ReplaceElseCreate,
            documents: ImportMode::Ignore,
            acl: ImportMode::Ignore,
            replace_db_properties: false,
            replica_required: false,
            compile_lotusscript: false,
        })?;
        let mut restored = Vec::new();
        let mut log = Vec::new();
        let mut warnings = Vec::new();
        for ((e, bytes), before) in selected.iter().zip(&files).zip(&existing) {
            let r = importer.import(db, bytes)?;
            log.extend(r.log);
            let mut after = reread(db, &e.unid).ok();
            if after.is_none() {
                // The importer creates deleted elements under a new UNID; move it back.
                match r.note_ids.as_slice() {
                    [temp] => after = Some(recreate_with_unid(db, *temp, &e.unid)?),
                    ids => warnings.push(format!("{} ({}) was imported as {} note(s) under another UNID and could not be moved back", e.name, e.unid, ids.len())),
                }
            }
            if let Some(x) = &after {
                if x.design_type != e.design_type {
                    warnings.push(format!("{} was restored but classifies as {}", e.unid, x.design_type));
                }
                if tidy_imported(db, x)? {
                    after = Some(reread(db, &e.unid)?);
                }
            }
            restored.push(RestoredElement {
                unid: e.unid.clone(),
                name: e.name.clone(),
                design_type: e.design_type,
                action: if before.is_some() { "replaced" } else { "recreated" }.into(),
                element: after,
            });
        }
        Ok(RestoreResult { snapshot_id: m.id.clone(), dry_run: false, restored, log, warnings, pre_restore_snapshot_id: pre })
    })
}

// ---------------------------------------------------------------------------------------------
// design_diff
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DiffArgs {
    pub database_path: String,
    pub design_type: Option<DesignType>,
    pub name: Option<String>,
    pub unid: Option<String>,
    pub note_id: Option<String>,
    /// Compare with the same element (matched by `design_type` + name, or the selector above)
    /// in this other database.
    pub other_database_path: Option<String>,
    /// Compare with this snapshot's copy of the element (matched by UNID).
    pub snapshot_id: Option<String>,
    /// Compare with this DXL text.
    pub dxl: Option<String>,
    /// Representation to compare (default dxl; snapshots always compare raw).
    pub format: Option<DxlFormat>,
    /// Lines of context in the unified diff (default 3).
    pub context_lines: Option<usize>,
    /// Leave out generated code items (LotusScript object code, XPages classes) that change
    /// whenever source is recompiled (default true).
    #[serde(default = "yes")]
    pub ignore_compiled_code: bool,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct DiffResult {
    pub identical: bool,
    pub left: String,
    pub right: String,
    pub format: DxlFormat,
    pub lines_added: usize,
    pub lines_removed: usize,
    pub diff: String,
    pub truncated: bool,
}

pub fn diff(s: &mut Session, a: DiffArgs) -> Result<DiffResult> {
    let sources = [a.other_database_path.is_some(), a.snapshot_id.is_some(), a.dxl.is_some()].iter().filter(|b| **b).count();
    if sources != 1 {
        return Err(DominoError::invalid("provide exactly one of other_database_path, snapshot_id or dxl to compare against"));
    }
    let format = if a.snapshot_id.is_some() { DxlFormat::Raw } else { a.format.unwrap_or_default() };
    let sel = selector(a.design_type, &a.name, &a.unid, &a.note_id);
    let (left_entry, left) = s.with_db(&a.database_path, Access::Read, |s, db| {
        let e = element::resolve(db, &sel)?;
        let note = open_full(db, &e)?;
        Ok((e.clone(), export(s, &note, format, Some(FILE_EXPORT_LIMIT))?))
    })?;
    let (right_label, right) = if let Some(other) = &a.other_database_path {
        // Prefer type+name matching across databases; NoteIDs are database-specific.
        let other_sel = if sel.unid.is_some() || sel.name.is_some() {
            sel.clone()
        } else {
            DesignSelector { design_type: Some(left_entry.design_type), name: Some(left_entry.name.clone()), unid: None, note_id: None }
        };
        let text = s.with_db(other, Access::Read, |s, db| {
            let e = element::resolve(db, &other_sel)?;
            let note = open_full(db, &e)?;
            export(s, &note, format, Some(FILE_EXPORT_LIMIT))
        })?;
        (format!("{other}: {} {}", left_entry.design_type, left_entry.name), text)
    } else if let Some(id) = &a.snapshot_id {
        let store = Store::new(&s.config.snapshots);
        let m = store.load(id)?;
        let el = m.elements.iter().find(|e| e.unid.eq_ignore_ascii_case(&left_entry.unid)).ok_or_else(|| {
            DominoError::invalid(format!("snapshot {id} does not contain {} '{}' ({})", left_entry.design_type, left_entry.name, left_entry.unid))
        })?;
        let bytes = store.read_element(&m, el)?;
        (format!("snapshot {id}"), String::from_utf8_lossy(&bytes).into_owned())
    } else {
        ("provided DXL".to_string(), a.dxl.clone().unwrap_or_default())
    };
    let l = dxl::normalize_with(&left, a.ignore_compiled_code);
    let r = dxl::normalize_with(&right, a.ignore_compiled_code);
    let left_label = format!("{}: {} {} (revision {})", a.database_path, left_entry.design_type, left_entry.name, left_entry.revision);
    let td = similar::TextDiff::from_lines(&r, &l);
    let (mut added, mut removed) = (0, 0);
    for c in td.iter_all_changes() {
        match c.tag() {
            similar::ChangeTag::Insert => added += 1,
            similar::ChangeTag::Delete => removed += 1,
            similar::ChangeTag::Equal => {}
        }
    }
    let mut text = td.unified_diff().context_radius(a.context_lines.unwrap_or(3)).header(&right_label, &left_label).to_string();
    let limit = s.config.max_content_bytes.min(512 * 1024);
    let truncated = text.len() > limit;
    if truncated {
        let mut cut = limit;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(cut);
    }
    Ok(DiffResult { identical: added == 0 && removed == 0, left: left_label, right: right_label, format, lines_added: added, lines_removed: removed, diff: text, truncated })
}

// ---------------------------------------------------------------------------------------------
// design_sign
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SignArgs {
    pub database_path: String,
    pub design_type: Option<DesignType>,
    pub name: Option<String>,
    pub unid: Option<String>,
    pub note_id: Option<String>,
    /// Several elements instead of the single selector.
    #[serde(default)]
    pub elements: Vec<DesignSelector>,
    /// Every element of these types (for example ["agent", "script_library"]).
    #[serde(default)]
    pub design_types: Vec<DesignType>,
    /// Single selector only: fail with REVISION_CONFLICT unless the element has this revision.
    pub expected_revision: Option<String>,
    /// Also sign active content (hotspots, buttons) in rich-text elements. Default true.
    #[serde(default = "yes")]
    pub sign_hotspots: bool,
    /// List what would be signed, and by whom, without signing.
    #[serde(default)]
    pub dry_run: bool,
    pub snapshot: Option<bool>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct SignedElement {
    pub element: DesignEntry,
    pub previous_signature: SignatureInfo,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signature: Option<SignatureInfo>,
    /// Whether rich-text hotspots were signed (only reported for rich-text design elements).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hotspots_signed: Option<bool>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct SignFailure {
    pub unid: String,
    pub name: String,
    pub design_type: DesignType,
    pub code: ErrorCode,
    pub message: String,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct SignResult {
    pub dry_run: bool,
    /// The Notes identity whose ID signs (the identity this server runs as).
    pub signer: String,
    pub signed: Vec<SignedElement>,
    pub failed: Vec<SignFailure>,
    /// Elements not attempted because an earlier failure left the outcome uncertain.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub not_attempted: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot_id: Option<String>,
    pub warnings: Vec<String>,
}

fn has_rich_text_design(t: DesignType) -> bool {
    matches!(t, DesignType::Form | DesignType::Subform | DesignType::Page | DesignType::AboutDocument | DesignType::UsingDocument | DesignType::SharedAction | DesignType::View | DesignType::Folder)
}

/// Signs design elements with the current Notes ID (NSFNoteSign, plus NSFNoteSignHotspots for
/// rich-text elements) and verifies each saved signature. Only runs when explicitly called.
pub fn sign(s: &mut Session, a: SignArgs) -> Result<SignResult> {
    let single = a.design_type.is_some() || a.name.is_some() || a.unid.is_some() || a.note_id.is_some();
    let modes = [single, !a.elements.is_empty(), !a.design_types.is_empty()].iter().filter(|m| **m).count();
    if modes != 1 {
        return Err(DominoError::invalid("choose the elements with exactly one of: a selector (unid, note_id or name), `elements`, or `design_types`"));
    }
    if a.expected_revision.is_some() && !single {
        return Err(DominoError::invalid("expected_revision applies to a single selected element"));
    }
    let signer = crate::identity::current()?.canonical_name;
    let access = if a.dry_run { Access::Read } else { Access::Write };
    s.with_db(&a.database_path, access, |s, db| {
        let targets: Vec<DesignEntry> = if single {
            let e = element::resolve(db, &selector(a.design_type, &a.name, &a.unid, &a.note_id))?;
            check_revision(&e, a.expected_revision.as_deref())?;
            vec![e]
        } else if !a.elements.is_empty() {
            a.elements.iter().map(|sel| element::resolve(db, sel)).collect::<Result<_>>()?
        } else {
            element::enumerate(db, &a.design_types)?
        };
        let mut warnings = Vec::new();
        if targets.is_empty() {
            warnings.push("no design elements matched".into());
        }
        let mut signed = Vec::new();
        let mut failed = Vec::new();
        let mut not_attempted = Vec::new();
        if a.dry_run {
            for e in targets {
                let note = open_full(db, &e)?;
                signed.push(SignedElement { previous_signature: element::signature(&note), element: e, signature: None, hotspots_signed: None });
            }
            return Ok(SignResult { dry_run: true, signer: signer.clone(), signed, failed, not_attempted, snapshot_id: None, warnings });
        }
        let snapshot_id = maybe_snapshot(s, db, &a.database_path, &targets, "before design_sign", a.snapshot)?;
        let mut stop = false;
        let mut tidied: Vec<String> = Vec::new();
        for e in targets {
            if stop {
                not_attempted.push(format!("{} '{}' ({})", e.design_type, e.name, e.unid));
                continue;
            }
            let attempt = (|| -> Result<SignedElement> {
                let note = open_full(db, &e)?;
                let previous_signature = element::signature(&note);
                if repair_import_artifacts(&note)? {
                    tidied.push(e.name.clone());
                }
                let hotspots_signed = if a.sign_hotspots && has_rich_text_design(e.design_type) { Some(note.sign_hotspots()?) } else { None };
                note.sign()?;
                note.update(0).map_err(|err| if err.code == ErrorCode::ServerUnavailable { err.with_code(ErrorCode::OutcomeUnknown) } else { err })?;
                drop(note);
                let after = reread(db, &e.unid)?;
                let sig = element::signature(&open_full(db, &after)?);
                Ok(SignedElement { element: after, previous_signature, signature: Some(sig), hotspots_signed })
            })();
            match attempt {
                Ok(r) => {
                    let sig = r.signature.as_ref().unwrap();
                    if !sig.valid {
                        warnings.push(format!("{} '{}' was signed but its signature does not verify: {}", r.element.design_type, r.element.name, sig.problem.clone().unwrap_or_default()));
                    }
                    signed.push(r);
                }
                Err(err) => {
                    // A lost connection leaves the save's outcome unknown: stop instead of carrying on.
                    stop = matches!(err.code, ErrorCode::OutcomeUnknown | ErrorCode::ServerUnavailable);
                    failed.push(SignFailure { unid: e.unid.clone(), name: e.name.clone(), design_type: e.design_type, code: err.code, message: err.message });
                }
            }
        }
        if !tidied.is_empty() {
            warnings.push(format!("repaired DXL importer artifacts (duplicate $DesignerBuild/$DesignerVersion items or items with malformed names) before signing: {}", tidied.join(", ")));
        }
        Ok(SignResult { dry_run: false, signer: signer.clone(), signed, failed, not_attempted, snapshot_id, warnings })
    })
}
