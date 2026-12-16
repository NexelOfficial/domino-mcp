//! Targeted form and view editing (fields, subforms, events, columns, selection formula).
//!
//! Reads parse the Designer DXL of the element; writes change only the addressed DXL element
//! (everything else in the exported text stays byte-for-byte), then go through the shared
//! DXL write pipeline (native importer with UNID forced, unrepresentable items preserved,
//! LotusScript compiled with rollback, re-read and verified). Property names and values are
//! the DXL DTD's: friendly names map 1:1 to DXL attributes and code events.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::database::Database;
use crate::design::compile::{CompileState, Diagnostic};
use crate::design::dxledit::{self, code, order, Edits, Elem, Part};
use crate::design::element::{self, DesignEntry, SignatureInfo};
use crate::design::structure::{self, ColumnInfo, EventCode, FieldInfo, FormStructure, SubformRef, ViewStructure, COMPUTED_KINDS};
use crate::design::DesignType;
use crate::dxl::{ExportFormat, Exporter};
use crate::error::{DominoError, ErrorCode, Result};
use crate::{Access, Session};

use super::design::{open_full, selector};
use super::source::{write_dxl, Compilation, DxlWrite};

fn yes() -> bool {
    true
}

// ---------------------------------------------------------------------------------------------
// Vocabulary (DXL DTD, domino_12_0_2.dtd and later)
// ---------------------------------------------------------------------------------------------

const FIELD_TYPES: &[&str] = &["text", "number", "datetime", "richtext", "keyword", "names", "authors", "readers", "password", "formula", "timezone", "richtextlite", "color"];
const FIELD_KINDS: &[&str] = &["editable", "computed", "computedfordisplay", "computedwhencomposed"];
/// <field> attributes settable through `attributes` (core ones have dedicated properties).
const FIELD_ATTRS: &[&str] = &[
    "taborder", "choicesdialog", "view", "viewdatabase", "viewcolumn", "lookupeachchar", "lookupaddressonrefresh", "protected", "sign", "seal",
    "listinputseparators", "listdisplayseparator", "computeaftervalidation", "defaultfocus", "showdelimiters", "showonline", "allowtabout",
    "useappletinbrowser", "runexitingonchange", "literalize", "usenotesstyle", "width", "height", "heighttype", "alignwithparagraph", "multiline",
    "fieldhint", "useoscontrolinbrowser", "onlyallow", "firstdisplay", "fieldhelp", "storageformat", "bgcolor", "borderstyle", "htmlid", "htmlclass",
    "htmlstyle", "htmltitle", "extrahtmlattrs", "externalname", "metadataname", "dataconnectionresource", "storelocally", "dataconnectionfield",
];
/// <column> attributes settable through `attributes`.
const COLUMN_ATTRS: &[&str] = &[
    "align", "showasicons", "resizable", "editable", "twisties", "sortnocase", "sortnoaccent", "separatemultiplevalues", "resort", "resorttoview",
    "resort2", "resort2column", "totals", "hidedetailrows", "showaslinks", "listseparator", "flatinr5", "showascolor", "userdefinable",
    "profiledocname", "usecolumnformula", "hidecolumntitle", "hideinr5", "deferindexcreation", "extwindowwidth", "justifysecondrow", "viewisnarrow",
    "sequence", "tileviewer", "linenumber", "extattrs", "publish", "formatdatatype",
];
const FORM_FORMULA_EVENTS: &[&str] = &["windowtitle", "webqueryopen", "webquerysave", "htmlhead", "htmlbody", "targetframe", "helprequest", "alternatehtml", "htmlattributes"];
const FORM_SCRIPT_EVENTS: &[&str] = &[
    "queryopen", "postopen", "queryclose", "queryrecalc", "postrecalc", "querysave", "querymodechange", "postmodechange", "postsave", "querysend", "postsend",
    "onhelp", "onload", "onunload", "onsubmit", "initialize", "terminate",
];
const SECTION_EVENTS: &[&str] = &["options", "declarations", "jsheader"];

fn check_formula(text: &str, location: &str) -> Result<()> {
    if let Err(Ok(d)) = crate::formula::compile(text) {
        return Err(DominoError::new(ErrorCode::CompilationFailed, format!("formula for {location} has a syntax error at line {}, column {}: {}", d.line, d.column, d.message))
            .with_details(serde_json::json!({ "diagnostics": [Diagnostic { line: Some(d.line), module_line: None, column: Some(d.column), message: d.message, location: Some(location.into()) }], "saved": false })));
    }
    Ok(())
}

fn check_enum(value: &str, allowed: &[&str], what: &str) -> Result<()> {
    if allowed.contains(&value) {
        Ok(())
    } else {
        Err(DominoError::invalid(format!("{what} '{value}' is not valid; use one of: {}", allowed.join(", "))))
    }
}

fn check_attrs<'a>(attrs: impl Iterator<Item = &'a String>, allowed: &[&str], element: &str) -> Result<()> {
    for k in attrs {
        if !allowed.contains(&k.as_str()) {
            return Err(DominoError::invalid(format!("'{k}' is not a settable DXL <{element}> attribute here; allowed: {}", allowed.join(", "))));
        }
    }
    Ok(())
}

fn bool_str(b: bool) -> String {
    if b { "true".into() } else { "false".into() }
}

// ---------------------------------------------------------------------------------------------
// Shared plumbing
// ---------------------------------------------------------------------------------------------

/// Common target and safety arguments of the structured tools (flattened by hand into each
/// argument struct because they deny unknown fields).
struct Target<'a> {
    database_path: &'a str,
    default_type: DesignType,
    allowed: &'a [DesignType],
    name: Option<&'a String>,
    design_type: Option<DesignType>,
    unid: Option<&'a String>,
    note_id: Option<&'a String>,
}

fn resolve(db: &Database, t: &Target) -> Result<DesignEntry> {
    let design_type = match (t.design_type, t.name) {
        (Some(d), _) => Some(d),
        (None, Some(_)) => Some(t.default_type),
        _ => None,
    };
    let e = element::resolve(db, &selector(design_type, &t.name.cloned(), &t.unid.cloned(), &t.note_id.cloned()))?;
    if !t.allowed.contains(&e.design_type) {
        return Err(DominoError::invalid(format!("{} '{}' is a {}; this tool works on {}", e.design_type, e.name, e.design_type, t.allowed.iter().map(|d| d.to_string()).collect::<Vec<_>>().join(", "))));
    }
    Ok(e)
}

fn export(db: &Database, e: &DesignEntry) -> Result<String> {
    Exporter::new(ExportFormat::Dxl, usize::MAX)?.export_note(&open_full(db, e)?)
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct StructureWriteResult {
    pub element: DesignEntry,
    pub dry_run: bool,
    pub changed: bool,
    /// Diff of the element's Designer DXL.
    pub diff: String,
    pub compilation: Compilation,
    /// The change was found in the re-read element.
    pub verified: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_revision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<FieldInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<ColumnInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub columns: Option<Vec<ColumnInfo>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event: Option<EventCode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subforms: Option<Vec<SubformRef>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selection_formula: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signature: Option<SignatureInfo>,
    /// Items DXL cannot carry that were copied over from the previous version.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub preserved_items: Vec<String>,
    pub warnings: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot_id: Option<String>,
}

struct Safety<'a> {
    expected_revision: Option<&'a String>,
    dry_run: bool,
    snapshot: Option<bool>,
    compile_lotusscript: bool,
}

/// What a structured edit produced: new DXL plus the bookkeeping for the write.
struct Edited {
    dxl: String,
    /// Items of the previous version not to carry over (placeholders of removed fields).
    drop_items: Vec<String>,
    warnings: Vec<String>,
    /// True when LotusScript changed (compile result is then authoritative).
    lotusscript: bool,
}

fn diff_of(old: &str, new: &str) -> String {
    let mut d = similar::TextDiff::from_lines(old, new).unified_diff().context_radius(2).header("dxl (current)", "dxl (new)").to_string();
    if d.len() > 64 * 1024 {
        let mut cut = 64 * 1024;
        while !d.is_char_boundary(cut) {
            cut -= 1;
        }
        d.truncate(cut);
        d.push_str("\n... (diff truncated)\n");
    }
    d
}

/// Runs a structured edit: resolve, export, edit, then dry-run or write and verify.
fn run_edit(
    s: &mut Session,
    t: Target,
    safety: Safety,
    reason: &'static str,
    edit: impl Fn(&Database, &DesignEntry, &str) -> Result<Edited>,
    verify: impl Fn(&str, &mut StructureWriteResult) -> Result<bool>,
) -> Result<StructureWriteResult> {
    let access = if safety.dry_run { Access::Read } else { Access::Write };
    let path = t.database_path.to_string();
    s.with_db(&path, access, |s, db| {
        let target = resolve(db, &t)?;
        if let Some(r) = safety.expected_revision {
            if *r != target.revision {
                return Err(DominoError::new(ErrorCode::RevisionConflict, format!("{} '{}' was modified: expected revision {r}, current revision {}", target.design_type, target.name, target.revision))
                    .with_details(serde_json::json!({ "expected_revision": r, "current_revision": target.revision })));
            }
        }
        let old_dxl = export(db, &target)?;
        let ed = edit(db, &target, &old_dxl)?;
        let diff = diff_of(&old_dxl, &ed.dxl);
        let mut result = StructureWriteResult {
            element: target.clone(),
            dry_run: safety.dry_run,
            changed: ed.dxl != old_dxl,
            diff: diff.clone(),
            compilation: Compilation { status: CompileState::NotRequested, required: false, native_status: None, diagnostics: vec![], note: None },
            verified: false,
            previous_revision: None,
            field: None,
            column: None,
            columns: None,
            event: None,
            subforms: None,
            selection_formula: None,
            signature: None,
            preserved_items: vec![],
            warnings: ed.warnings.clone(),
            snapshot_id: None,
        };
        if !result.changed {
            result.verified = true;
            result.warnings.push("nothing to change: the element already has the requested state".into());
            verify(&old_dxl, &mut result)?;
            return Ok(result);
        }
        // The edited DXL must still parse before anything is written.
        dxledit::parse(&ed.dxl).map_err(|e| DominoError::internal(format!("edited DXL is not well-formed: {}", e.message)))?;
        if safety.dry_run {
            result.compilation.note = Some(if ed.lotusscript { "LotusScript is compiled after the import; a dry run cannot compile it".into() } else { "formulas were syntax-checked with NSFFormulaCompile".into() });
            verify(&ed.dxl, &mut result)?;
            return Ok(result);
        }
        let old = open_full(db, &target)?;
        let w = write_dxl(
            s,
            db,
            &target,
            old,
            &ed.dxl,
            DxlWrite {
                path: &path,
                compile: safety.compile_lotusscript,
                save_on_compile_error: false,
                snapshot: safety.snapshot,
                reason,
                drop_items: &ed.drop_items,
                edited_units: &[],
                diff: &diff,
                fallback: Compilation { status: CompileState::NotRequested, required: false, native_status: None, diagnostics: vec![], note: Some("no LotusScript in this element".into()) },
            },
        )?;
        result.element = w.after;
        result.previous_revision = Some(target.revision.clone());
        result.compilation = w.compilation;
        result.signature = Some(w.signature);
        result.snapshot_id = w.snapshot_id;
        result.preserved_items = w.preserved;
        result.warnings.extend(w.warnings);
        result.verified = verify(&w.dxl, &mut result)?;
        if !result.verified {
            result.warnings.insert(0, "the re-read element does not show the requested change exactly (see the returned state)".into());
        }
        Ok(result)
    })
}

// ---------------------------------------------------------------------------------------------
// Reads
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FormArgs {
    pub database_path: String,
    /// Form name or alias (subform/page with design_type).
    pub form: Option<String>,
    /// form (default), subform or page.
    pub design_type: Option<DesignType>,
    pub unid: Option<String>,
    pub note_id: Option<String>,
}

const FORM_TYPES: &[DesignType] = &[DesignType::Form, DesignType::Subform, DesignType::Page];
const VIEW_TYPES: &[DesignType] = &[DesignType::View, DesignType::Folder];

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct FieldSummary {
    pub index: usize,
    pub name: String,
    pub shared: bool,
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub field_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    pub allow_multi_values: bool,
    pub in_table: bool,
    /// Formulas and events present (default_value, computed_formula, input_validation, ...).
    pub code: Vec<String>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ListFieldsResult {
    pub element: DesignEntry,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub form_type: Option<String>,
    pub count: usize,
    pub fields: Vec<FieldSummary>,
    pub subforms: Vec<SubformRef>,
}

fn read_form(s: &mut Session, a: &FormArgs) -> Result<(DesignEntry, FormStructure, String)> {
    s.with_db(&a.database_path, Access::Read, |_, db| {
        let e = resolve(db, &Target { database_path: &a.database_path, default_type: DesignType::Form, allowed: FORM_TYPES, name: a.form.as_ref(), design_type: a.design_type, unid: a.unid.as_ref(), note_id: a.note_id.as_ref() })?;
        let dxl = export(db, &e)?;
        let f = structure::form(&dxl)?;
        Ok((e, f, dxl))
    })
}

pub fn list_fields(s: &mut Session, a: FormArgs) -> Result<ListFieldsResult> {
    let (e, f, _) = read_form(s, &a)?;
    let fields: Vec<FieldSummary> = f
        .fields
        .iter()
        .map(|x| {
            let mut code = Vec::new();
            for (k, v) in [("default_value", &x.default_value), ("computed_formula", &x.computed_formula), ("input_translation", &x.input_translation), ("input_validation", &x.input_validation), ("html_attributes", &x.html_attributes)] {
                if v.is_some() {
                    code.push(k.to_string());
                }
            }
            code.extend(x.events.iter().map(|ev| format!("{} ({})", ev.event, ev.language)));
            FieldSummary { index: x.index, name: x.name.clone(), shared: x.shared, field_type: x.field_type.clone(), kind: x.kind.clone(), allow_multi_values: x.allow_multi_values, in_table: x.in_table, code }
        })
        .collect();
    Ok(ListFieldsResult { element: e, form_type: f.form_type, count: fields.len(), fields, subforms: f.subforms })
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FieldArgs {
    pub database_path: String,
    pub form: Option<String>,
    pub design_type: Option<DesignType>,
    pub unid: Option<String>,
    pub note_id: Option<String>,
    /// Field name (case-insensitive).
    pub field: String,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct GetFieldResult {
    pub element: DesignEntry,
    pub field: FieldInfo,
    /// The field's DXL as exported.
    pub dxl: String,
}

fn find_field<'a>(fields: &'a [FieldInfo], name: &str) -> Result<&'a FieldInfo> {
    let hits: Vec<&FieldInfo> = fields.iter().filter(|f| f.name.eq_ignore_ascii_case(name)).collect();
    match hits.as_slice() {
        [one] => Ok(one),
        [] => Err(DominoError::new(ErrorCode::ItemNotFound, format!("field '{name}' not found")).with_details(serde_json::json!({ "fields": fields.iter().map(|f| &f.name).collect::<Vec<_>>() }))),
        many => Err(DominoError::invalid(format!("field name '{name}' occurs {} times in this element", many.len()))),
    }
}

pub fn get_field(s: &mut Session, a: FieldArgs) -> Result<GetFieldResult> {
    let fa = FormArgs { database_path: a.database_path.clone(), form: a.form.clone(), design_type: a.design_type, unid: a.unid.clone(), note_id: a.note_id.clone() };
    let (e, f, dxl) = read_form(s, &fa)?;
    let field = find_field(&f.fields, &a.field)?.clone();
    let doc = dxledit::parse(&dxl)?;
    let node = structure::field_nodes(&doc).into_iter().nth(field.index - 1).ok_or_else(|| DominoError::internal("field index out of range"))?;
    Ok(GetFieldResult { element: e, dxl: dxl[node.range()].to_string(), field })
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct EventsResult {
    pub element: DesignEntry,
    pub events: Vec<EventCode>,
    /// Events DXL can hold at element level, for form_update_event.
    pub supported_events: Vec<String>,
}

pub fn get_events(s: &mut Session, a: FormArgs) -> Result<EventsResult> {
    let (e, f, _) = read_form(s, &a)?;
    let supported = SECTION_EVENTS.iter().chain(FORM_SCRIPT_EVENTS).chain(FORM_FORMULA_EVENTS).map(|s| s.to_string()).collect();
    Ok(EventsResult { element: e, events: f.events, supported_events: supported })
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ViewArgs {
    pub database_path: String,
    /// View name or alias (folder with design_type).
    pub view: Option<String>,
    /// view (default) or folder.
    pub design_type: Option<DesignType>,
    pub unid: Option<String>,
    pub note_id: Option<String>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ColumnsResult {
    pub element: DesignEntry,
    #[serde(flatten)]
    pub view: ViewStructure,
}

pub fn get_columns(s: &mut Session, a: ViewArgs) -> Result<ColumnsResult> {
    s.with_db(&a.database_path, Access::Read, |_, db| {
        let e = resolve(db, &Target { database_path: &a.database_path, default_type: DesignType::View, allowed: VIEW_TYPES, name: a.view.as_ref(), design_type: a.design_type, unid: a.unid.as_ref(), note_id: a.note_id.as_ref() })?;
        let v = structure::view(&export(db, &e)?)?;
        Ok(ColumnsResult { element: e, view: v })
    })
}

// ---------------------------------------------------------------------------------------------
// Field writes
// ---------------------------------------------------------------------------------------------

/// Properties of a field. Formulas are syntax-checked with NSFFormulaCompile before saving;
/// an empty string removes a formula.
#[derive(Debug, Clone, Default, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FieldProps {
    /// New field name (form_update_field renames).
    pub name: Option<String>,
    /// text, number, datetime, richtext, keyword, names, authors, readers, password, formula,
    /// timezone, richtextlite, color.
    #[serde(rename = "type")]
    pub field_type: Option<String>,
    /// editable, computed, computedwhencomposed, computedfordisplay.
    pub kind: Option<String>,
    pub allow_multi_values: Option<bool>,
    pub description: Option<String>,
    /// Default value formula (editable fields).
    pub default_value: Option<String>,
    /// Value formula (computed fields); stored in the same DXL event as default_value.
    pub computed_formula: Option<String>,
    pub input_translation: Option<String>,
    pub input_validation: Option<String>,
    pub html_attributes: Option<String>,
    /// Literal choices for keyword fields (replaces existing choices).
    pub keyword_choices: Option<Vec<String>>,
    /// Other DXL <field> attributes (string values; null removes the attribute).
    #[serde(default)]
    pub attributes: BTreeMap<String, Option<String>>,
    /// Not a native construct: Notes fields have no "required" flag. Rejected with guidance.
    pub required: Option<bool>,
}

fn validate_props(p: &FieldProps, location: &str) -> Result<()> {
    if p.required.is_some() {
        return Err(DominoError::invalid(
            "Notes form fields have no native 'required' flag; express it with input_validation, e.g. @If(@ThisValue = \"\"; @Failure(\"... is required\"); @Success)",
        ));
    }
    if let Some(t) = &p.field_type {
        check_enum(t, FIELD_TYPES, "field type")?;
    }
    if let Some(k) = &p.kind {
        check_enum(k, FIELD_KINDS, "field kind")?;
    }
    if let Some(n) = &p.name {
        if n.trim().is_empty() || n.chars().any(|c| c.is_whitespace()) {
            return Err(DominoError::invalid(format!("'{n}' is not a usable field name (no spaces)")));
        }
    }
    check_attrs(p.attributes.keys(), FIELD_ATTRS, "field")?;
    if p.default_value.is_some() && p.computed_formula.is_some() {
        return Err(DominoError::invalid("default_value and computed_formula are the same DXL event; give one"));
    }
    for (what, f) in [("default value", &p.default_value), ("computed formula", &p.computed_formula), ("input translation", &p.input_translation), ("input validation", &p.input_validation), ("HTML attributes", &p.html_attributes)] {
        if let Some(t) = f.as_deref().filter(|t| !t.trim().is_empty()) {
            check_formula(t, &format!("{location} {what}"))?;
        }
    }
    Ok(())
}

fn set_formula(f: &mut Elem, event: &str, text: &Option<String>) {
    match text {
        None => {}
        Some(t) if t.trim().is_empty() => {
            f.remove_children(|c| c.name == "code" && c.attr("event") == Some(event));
        }
        Some(t) => f.upsert(code(event, "formula", t), |c| c.attr("event") == Some(event), order::FIELD),
    }
}

/// Applies properties to a <field> element.
fn apply_props(f: &mut Elem, p: &FieldProps) {
    if let Some(n) = &p.name {
        f.set_attr("name", Some(n.clone()));
        if f.attr("htmlid").is_some() {
            f.set_attr("htmlid", Some(n.clone()));
        }
    }
    if let Some(t) = &p.field_type {
        f.set_attr("type", Some(t.clone()));
    }
    if let Some(k) = &p.kind {
        f.set_attr("kind", Some(k.clone()));
    }
    if let Some(m) = p.allow_multi_values {
        f.set_attr("allowmultivalues", Some(bool_str(m)));
    }
    if let Some(d) = &p.description {
        f.set_attr("description", (!d.is_empty()).then(|| d.clone()));
    }
    set_formula(f, "defaultvalue", if p.computed_formula.is_some() { &p.computed_formula } else { &p.default_value });
    set_formula(f, "inputtranslation", &p.input_translation);
    set_formula(f, "inputvalidation", &p.input_validation);
    set_formula(f, "htmlattributes", &p.html_attributes);
    if let Some(choices) = &p.keyword_choices {
        let ui = f.child("keywords").and_then(|k| k.attr("ui")).unwrap_or("dialoglist").to_string();
        let mut list = Elem::new("textlist");
        for c in choices {
            list = list.with_child(Elem::new("text").with_text(c.clone()));
        }
        f.upsert(Elem::new("keywords").with_attr("ui", ui).with_child(list), |_| true, order::FIELD);
    }
    for (k, v) in &p.attributes {
        f.set_attr(k, v.clone());
    }
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AddFieldArgs {
    pub database_path: String,
    pub form: Option<String>,
    pub design_type: Option<DesignType>,
    pub unid: Option<String>,
    pub note_id: Option<String>,
    /// The new field; name and type are required.
    pub field: FieldProps,
    /// Insert in a new paragraph after the paragraph holding this field (default: end of the body).
    pub after_field: Option<String>,
    /// Insert in a new paragraph before the paragraph holding this field.
    pub before_field: Option<String>,
    /// Text placed before the field in its paragraph (e.g. "Customer: ").
    pub label: Option<String>,
    pub expected_revision: Option<String>,
    #[serde(default)]
    pub dry_run: bool,
    pub snapshot: Option<bool>,
}

fn paragraph_of<'a, 'i>(n: roxmltree::Node<'a, 'i>) -> Option<roxmltree::Node<'a, 'i>> {
    n.ancestors().find(|a| a.has_tag_name("par"))
}

fn field_node<'a, 'i>(doc: &'a roxmltree::Document<'i>, name: &str) -> Result<roxmltree::Node<'a, 'i>> {
    let hits: Vec<_> = structure::field_nodes(doc).into_iter().filter(|n| n.attribute("name").is_some_and(|x| x.eq_ignore_ascii_case(name))).collect();
    match hits.as_slice() {
        [one] => Ok(*one),
        [] => Err(DominoError::new(ErrorCode::ItemNotFound, format!("field '{name}' not found in this element"))),
        _ => Err(DominoError::invalid(format!("field name '{name}' occurs {} times in this element", hits.len()))),
    }
}

/// Byte offset and paragraph `def` for a new paragraph relative to an anchor field, or at the
/// end of the body rich text.
fn new_paragraph_position(dxl: &str, doc: &roxmltree::Document, after: Option<&str>, before: Option<&str>) -> Result<(usize, Option<String>)> {
    if after.is_some() && before.is_some() {
        return Err(DominoError::invalid("give after_field or before_field, not both"));
    }
    if let Some(name) = after.or(before) {
        let f = field_node(doc, name)?;
        let par = paragraph_of(f).ok_or_else(|| DominoError::unsupported(format!("field '{name}' is not inside a paragraph")))?;
        let def = par.attribute("def").map(str::to_string);
        return Ok((if after.is_some() { par.range().end } else { par.range().start }, def));
    }
    let rt = doc
        .root_element()
        .children()
        .find(|c| c.has_tag_name("body"))
        .and_then(|b| b.children().find(|c| c.has_tag_name("richtext")))
        .ok_or_else(|| DominoError::unsupported("this element has no body rich text to add to"))?;
    let def = rt.children().filter(|c| c.has_tag_name("par")).last().and_then(|p| p.attribute("def")).map(str::to_string);
    Ok((dxledit::end_tag_start(dxl, rt), def))
}

fn paragraph(def: Option<String>, label: Option<&str>, content: Elem) -> Elem {
    let mut p = Elem::new("par");
    if let Some(d) = def {
        p.set_attr("def", Some(d));
    }
    if let Some(l) = label.filter(|l| !l.is_empty()) {
        p.children.push(Part::Text(l.to_string()));
    }
    p.children.push(Part::Elem(content));
    p
}

fn field_target<'a>(database_path: &'a str, form: &'a Option<String>, design_type: Option<DesignType>, unid: &'a Option<String>, note_id: &'a Option<String>) -> Target<'a> {
    Target { database_path, default_type: DesignType::Form, allowed: FORM_TYPES, name: form.as_ref(), design_type, unid: unid.as_ref(), note_id: note_id.as_ref() }
}

fn verify_field(dxl: &str, name: &str, p: &FieldProps, out: &mut StructureWriteResult) -> Result<bool> {
    let f = structure::form(dxl)?;
    let Some(field) = f.fields.iter().find(|x| x.name.eq_ignore_ascii_case(name)) else { return Ok(false) };
    let mut ok = true;
    if let Some(t) = &p.field_type {
        ok &= field.field_type.as_deref() == Some(t.as_str());
    }
    if let Some(k) = &p.kind {
        ok &= field.kind.as_deref() == Some(k.as_str());
    }
    if let Some(m) = p.allow_multi_values {
        ok &= field.allow_multi_values == m;
    }
    let formula_ok = |want: &Option<String>, have: &Option<String>| match want {
        None => true,
        Some(w) if w.trim().is_empty() => have.is_none(),
        Some(w) => have.as_deref().map(str::trim_end) == Some(w.trim_end()),
    };
    let computed = field.kind.as_deref().is_some_and(|k| COMPUTED_KINDS.contains(&k));
    let value_slot = if computed { &field.computed_formula } else { &field.default_value };
    ok &= formula_ok(if p.computed_formula.is_some() { &p.computed_formula } else { &p.default_value }, value_slot);
    ok &= formula_ok(&p.input_translation, &field.input_translation);
    ok &= formula_ok(&p.input_validation, &field.input_validation);
    ok &= formula_ok(&p.html_attributes, &field.html_attributes);
    out.field = Some(field.clone());
    Ok(ok)
}

pub fn add_field(s: &mut Session, a: AddFieldArgs) -> Result<StructureWriteResult> {
    let name = a.field.name.clone().ok_or_else(|| DominoError::invalid("field.name is required"))?;
    let field_type = a.field.field_type.clone().ok_or_else(|| DominoError::invalid("field.type is required"))?;
    validate_props(&a.field, &format!("field '{name}'"))?;
    let kind = a.field.kind.clone().unwrap_or_else(|| "editable".into());
    if a.field.computed_formula.is_some() && !COMPUTED_KINDS.contains(&kind.as_str()) {
        return Err(DominoError::invalid("computed_formula needs kind computed, computedwhencomposed or computedfordisplay"));
    }
    let props = a.field.clone();
    let t = field_target(&a.database_path, &a.form, a.design_type, &a.unid, &a.note_id);
    let safety = Safety { expected_revision: a.expected_revision.as_ref(), dry_run: a.dry_run, snapshot: a.snapshot, compile_lotusscript: true };
    let (after, before, label) = (a.after_field.clone(), a.before_field.clone(), a.label.clone());
    let vname = name.clone();
    let vprops = props.clone();
    run_edit(
        s,
        t,
        safety,
        "before form_add_field",
        move |_, _, dxl| {
            let doc = dxledit::parse(dxl)?;
            if structure::field_nodes(&doc).iter().any(|n| n.attribute("name").is_some_and(|x| x.eq_ignore_ascii_case(&name))) {
                return Err(DominoError::new(ErrorCode::InvalidParameter, format!("a field named '{name}' already exists in this element")));
            }
            let mut f = Elem::new("field").with_attr("type", field_type.clone()).with_attr("kind", kind.clone()).with_attr("name", name.clone());
            let mut rest = props.clone();
            rest.name = None;
            rest.field_type = None;
            rest.kind = None;
            apply_props(&mut f, &rest);
            let (at, def) = new_paragraph_position(dxl, &doc, after.as_deref(), before.as_deref())?;
            let mut edits = Edits::default();
            edits.insert(at, paragraph(def, label.as_deref(), f).render());
            Ok(Edited { dxl: edits.apply(dxl)?, drop_items: vec![], warnings: vec![], lotusscript: false })
        },
        move |dxl, out| verify_field(dxl, &vname, &vprops, out),
    )
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateFieldArgs {
    pub database_path: String,
    pub form: Option<String>,
    pub design_type: Option<DesignType>,
    pub unid: Option<String>,
    pub note_id: Option<String>,
    pub field: String,
    /// Only the properties given change; everything else on the field is kept.
    pub changes: FieldProps,
    pub expected_revision: Option<String>,
    #[serde(default)]
    pub dry_run: bool,
    pub snapshot: Option<bool>,
}

pub fn update_field(s: &mut Session, a: UpdateFieldArgs) -> Result<StructureWriteResult> {
    validate_props(&a.changes, &format!("field '{}'", a.field))?;
    let t = field_target(&a.database_path, &a.form, a.design_type, &a.unid, &a.note_id);
    let safety = Safety { expected_revision: a.expected_revision.as_ref(), dry_run: a.dry_run, snapshot: a.snapshot, compile_lotusscript: true };
    let field = a.field.clone();
    let changes = a.changes.clone();
    let final_name = a.changes.name.clone().unwrap_or_else(|| a.field.clone());
    let vprops = a.changes.clone();
    run_edit(
        s,
        t,
        safety,
        "before form_update_field",
        move |_, _, dxl| {
            let doc = dxledit::parse(dxl)?;
            let node = field_node(&doc, &field)?;
            if node.has_tag_name("sharedfieldref") {
                return Err(DominoError::unsupported(format!("'{field}' is a shared field; change it in the shared field element (design_type shared_field)")));
            }
            let mut warnings = Vec::new();
            let mut drop_items = Vec::new();
            if let Some(n) = &changes.name {
                if !n.eq_ignore_ascii_case(&field) && structure::field_nodes(&doc).iter().any(|x| x.attribute("name").is_some_and(|y| y.eq_ignore_ascii_case(n))) {
                    return Err(DominoError::new(ErrorCode::InvalidParameter, format!("a field named '{n}' already exists in this element")));
                }
                drop_items.push(field.clone());
                warnings.push(format!("renaming a field does not rename items in existing documents, nor references to '{field}' in formulas, views or code (see application_get_field_usage)"));
            }
            let mut f = Elem::from_node(node);
            let kind = changes.kind.clone().or_else(|| f.attr("kind").map(str::to_string)).unwrap_or_else(|| "editable".into());
            let computed = COMPUTED_KINDS.contains(&kind.as_str());
            if changes.computed_formula.as_deref().is_some_and(|t| !t.trim().is_empty()) && !computed {
                return Err(DominoError::invalid("computed_formula needs kind computed, computedwhencomposed or computedfordisplay"));
            }
            if changes.kind.is_some() && changes.default_value.is_none() && changes.computed_formula.is_none() && f.elems().any(|c| c.name == "code" && c.attr("event") == Some("defaultvalue")) {
                warnings.push(format!("the existing {} formula now acts as the field's {} formula", if computed { "default value" } else { "computed" }, if computed { "computed" } else { "default value" }));
            }
            apply_props(&mut f, &changes);
            let mut edits = Edits::default();
            edits.replace(node.range(), f.render());
            Ok(Edited { dxl: edits.apply(dxl)?, drop_items, warnings, lotusscript: false })
        },
        move |dxl, out| verify_field(dxl, &final_name, &vprops, out),
    )
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RemoveFieldArgs {
    pub database_path: String,
    pub form: Option<String>,
    pub design_type: Option<DesignType>,
    pub unid: Option<String>,
    pub note_id: Option<String>,
    pub field: String,
    /// Also remove the field's paragraph when it holds nothing but the field and a label.
    #[serde(default)]
    pub remove_paragraph: bool,
    pub expected_revision: Option<String>,
    #[serde(default)]
    pub dry_run: bool,
    pub snapshot: Option<bool>,
}

pub fn remove_field(s: &mut Session, a: RemoveFieldArgs) -> Result<StructureWriteResult> {
    let t = field_target(&a.database_path, &a.form, a.design_type, &a.unid, &a.note_id);
    let safety = Safety { expected_revision: a.expected_revision.as_ref(), dry_run: a.dry_run, snapshot: a.snapshot, compile_lotusscript: true };
    let field = a.field.clone();
    let vfield = a.field.clone();
    let remove_par = a.remove_paragraph;
    run_edit(
        s,
        t,
        safety,
        "before form_remove_field",
        move |_, _, dxl| {
            let doc = dxledit::parse(dxl)?;
            let node = field_node(&doc, &field)?;
            let mut edits = Edits::default();
            let mut warnings = vec![format!("items named '{field}' in existing documents are not removed; formulas or code referring to it are not changed")];
            let par = paragraph_of(node);
            let only_label = par.is_some_and(|p| p.children().filter(|c| c.is_element()).count() == 1);
            match par {
                Some(p) if remove_par && only_label => edits.remove(p.range()),
                _ => {
                    edits.remove(node.range());
                    if par.is_some_and(|p| p.children().any(|c| c.is_text() && !c.text().unwrap_or("").trim().is_empty())) {
                        warnings.push("the paragraph's label text was kept (remove_paragraph=true removes it)".into());
                    }
                }
            }
            Ok(Edited { dxl: edits.apply(dxl)?, drop_items: vec![field.clone()], warnings, lotusscript: false })
        },
        move |dxl, _| Ok(!structure::form(dxl)?.fields.iter().any(|f| f.name.eq_ignore_ascii_case(&vfield))),
    )
}

// ---------------------------------------------------------------------------------------------
// Subforms
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SubformArgs {
    pub database_path: String,
    pub form: Option<String>,
    pub design_type: Option<DesignType>,
    pub unid: Option<String>,
    pub note_id: Option<String>,
    /// Subform name.
    pub subform: String,
    /// form_add_subform: insert after the paragraph holding this field (default: end of body).
    pub after_field: Option<String>,
    pub before_field: Option<String>,
    pub expected_revision: Option<String>,
    #[serde(default)]
    pub dry_run: bool,
    pub snapshot: Option<bool>,
}

pub fn add_subform(s: &mut Session, a: SubformArgs) -> Result<StructureWriteResult> {
    let t = field_target(&a.database_path, &a.form, a.design_type, &a.unid, &a.note_id);
    let safety = Safety { expected_revision: a.expected_revision.as_ref(), dry_run: a.dry_run, snapshot: a.snapshot, compile_lotusscript: true };
    let (name, vname) = (a.subform.clone(), a.subform.clone());
    let (after, before) = (a.after_field.clone(), a.before_field.clone());
    run_edit(
        s,
        t,
        safety,
        "before form_add_subform",
        move |db, _, dxl| {
            let sub = element::resolve(db, &selector(Some(DesignType::Subform), &Some(name.clone()), &None, &None)).map_err(|e| {
                if e.code == ErrorCode::DesignNotFound { DominoError::new(ErrorCode::DesignNotFound, format!("subform '{name}' does not exist in this database")) } else { e }
            })?;
            let doc = dxledit::parse(dxl)?;
            if doc.descendants().any(|n| n.has_tag_name("subformref") && n.attribute("name").is_some_and(|x| x.eq_ignore_ascii_case(&sub.name) || sub.aliases.iter().any(|al| al.eq_ignore_ascii_case(x)))) {
                return Err(DominoError::new(ErrorCode::InvalidParameter, format!("subform '{}' is already inserted in this element", sub.name)));
            }
            // <subformref> is a rich-text block (a sibling of <par>, not inside one).
            let (at, _) = new_paragraph_position(dxl, &doc, after.as_deref(), before.as_deref())?;
            let mut edits = Edits::default();
            edits.insert(at, Elem::new("subformref").with_attr("name", sub.name.clone()).render());
            Ok(Edited { dxl: edits.apply(dxl)?, drop_items: vec![], warnings: vec![], lotusscript: false })
        },
        move |dxl, out| {
            let f = structure::form(dxl)?;
            let ok = f.subforms.iter().any(|x| x.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(&vname)));
            out.subforms = Some(f.subforms);
            Ok(ok)
        },
    )
}

pub fn remove_subform(s: &mut Session, a: SubformArgs) -> Result<StructureWriteResult> {
    if a.after_field.is_some() || a.before_field.is_some() {
        return Err(DominoError::invalid("after_field/before_field only apply to form_add_subform"));
    }
    let t = field_target(&a.database_path, &a.form, a.design_type, &a.unid, &a.note_id);
    let safety = Safety { expected_revision: a.expected_revision.as_ref(), dry_run: a.dry_run, snapshot: a.snapshot, compile_lotusscript: true };
    let (name, vname) = (a.subform.clone(), a.subform.clone());
    run_edit(
        s,
        t,
        safety,
        "before form_remove_subform",
        move |_, _, dxl| {
            let doc = dxledit::parse(dxl)?;
            let refs: Vec<_> = doc.descendants().filter(|n| n.has_tag_name("subformref") && n.attribute("name").is_some_and(|x| x.eq_ignore_ascii_case(&name))).collect();
            let node = match refs.as_slice() {
                [one] => *one,
                [] => return Err(DominoError::new(ErrorCode::ItemNotFound, format!("subform '{name}' is not inserted in this element (computed subforms are changed with form_update_event / design_update_source)"))),
                _ => return Err(DominoError::invalid(format!("subform '{name}' is inserted {} times", refs.len()))),
            };
            let mut edits = Edits::default();
            edits.remove(node.range());
            Ok(Edited { dxl: edits.apply(dxl)?, drop_items: vec![], warnings: vec![], lotusscript: false })
        },
        move |dxl, out| {
            let f = structure::form(dxl)?;
            let ok = !f.subforms.iter().any(|x| x.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(&vname)));
            out.subforms = Some(f.subforms);
            Ok(ok)
        },
    )
}

// ---------------------------------------------------------------------------------------------
// Element events
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateEventArgs {
    pub database_path: String,
    pub form: Option<String>,
    pub design_type: Option<DesignType>,
    pub unid: Option<String>,
    pub note_id: Option<String>,
    /// DXL event: queryopen, postopen, querysave, postsave, queryclose, querymodechange,
    /// postmodechange, queryrecalc, postrecalc, initialize, terminate, onload, onunload,
    /// onsubmit, windowtitle, webqueryopen, webquerysave, htmlhead, htmlbody, targetframe, ...,
    /// or the LotusScript sections options / declarations, or jsheader.
    pub event: String,
    /// lotusscript, formula or javascript.
    pub language: String,
    /// Complete code for the event (for LotusScript events the whole Sub ... End Sub).
    /// Empty removes the event code.
    pub code: String,
    pub expected_revision: Option<String>,
    #[serde(default)]
    pub dry_run: bool,
    pub snapshot: Option<bool>,
    #[serde(default = "yes")]
    pub compile_lotusscript: bool,
}

pub fn update_event(s: &mut Session, a: UpdateEventArgs) -> Result<StructureWriteResult> {
    let ev = a.event.to_ascii_lowercase();
    let lang = a.language.to_ascii_lowercase();
    check_enum(&lang, &["lotusscript", "formula", "javascript"], "language")?;
    let all: Vec<&str> = SECTION_EVENTS.iter().chain(FORM_SCRIPT_EVENTS).chain(FORM_FORMULA_EVENTS).copied().collect();
    check_enum(&ev, &all, "event")?;
    if FORM_FORMULA_EVENTS.contains(&ev.as_str()) && lang != "formula" {
        return Err(DominoError::invalid(format!("event '{ev}' holds a formula")));
    }
    if matches!(ev.as_str(), "options" | "declarations") && lang != "lotusscript" {
        return Err(DominoError::invalid(format!("section '{ev}' holds LotusScript")));
    }
    if lang == "formula" && !a.code.trim().is_empty() {
        check_formula(&a.code, &format!("event '{ev}'"))?;
    }
    let t = field_target(&a.database_path, &a.form, a.design_type, &a.unid, &a.note_id);
    let safety = Safety { expected_revision: a.expected_revision.as_ref(), dry_run: a.dry_run, snapshot: a.snapshot, compile_lotusscript: a.compile_lotusscript };
    let (code_text, vcode) = (a.code.clone(), a.code.clone());
    let (vev, vlang) = (ev.clone(), lang.clone());
    let section = SECTION_EVENTS.contains(&ev.as_str());
    let is_ls = lang == "lotusscript";
    run_edit(
        s,
        t,
        safety,
        "before form_update_event",
        move |_, _, dxl| {
            let doc = dxledit::parse(dxl)?;
            let root = doc.root_element();
            let globals = root.children().find(|c| c.has_tag_name("globals"));
            let container = if section { globals } else { Some(root) };
            let existing = container.and_then(|c| c.children().find(|x| x.has_tag_name("code") && x.attribute("event") == Some(ev.as_str())));
            let mut edits = Edits::default();
            let remove = code_text.trim().is_empty();
            match (existing, remove) {
                (Some(node), true) => {
                    // An emptied <globals> would be invalid (globals needs code+).
                    match globals.filter(|g| section && g.children().filter(|c| c.has_tag_name("code")).count() == 1) {
                        Some(g) => edits.remove(g.range()),
                        None => edits.remove(node.range()),
                    }
                }
                (None, true) => return Err(DominoError::new(ErrorCode::ItemNotFound, format!("event '{ev}' has no code to remove"))),
                (Some(node), false) => {
                    let mut c = Elem::from_node(node);
                    c.remove_children(|x| matches!(x.name.as_str(), "formula" | "lotusscript" | "javascript" | "simpleaction" | "java"));
                    c.children.push(Part::Elem(Elem::new(&lang).with_text(code_text.clone())));
                    edits.replace(node.range(), c.render());
                }
                (None, false) => {
                    let new_code = code(&ev, &lang, &code_text).render();
                    if section {
                        match globals {
                            Some(g) => edits.insert(dxledit::end_tag_start(dxl, g), new_code),
                            None => edits.insert(dxledit::insertion_point(dxl, root, "globals", order::FORM), format!("<globals>{new_code}</globals>")),
                        }
                    } else {
                        edits.insert(dxledit::insertion_point(dxl, root, "code", order::FORM), new_code);
                    }
                }
            }
            Ok(Edited { dxl: edits.apply(dxl)?, drop_items: vec![], warnings: vec![], lotusscript: is_ls })
        },
        move |dxl, out| {
            let f = structure::form(dxl)?;
            let found = f.events.into_iter().find(|e| e.event == vev && e.language == vlang);
            let ok = if vcode.trim().is_empty() { found.is_none() } else { found.as_ref().is_some_and(|e| e.text.trim_end() == vcode.trim_end()) };
            out.event = found;
            Ok(ok)
        },
    )
}

// ---------------------------------------------------------------------------------------------
// Columns and selection
// ---------------------------------------------------------------------------------------------

/// Column properties. Give `field` (show an item) or `formula` (computed column).
#[derive(Debug, Clone, Default, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ColumnProps {
    pub title: Option<String>,
    /// Item shown by the column (sets itemname, removes any formula).
    pub field: Option<String>,
    /// Column formula (syntax-checked with NSFFormulaCompile).
    pub formula: Option<String>,
    /// Programmatic column name (itemname) for formula columns; generated when omitted.
    pub item_name: Option<String>,
    /// ascending, descending or none.
    pub sort: Option<String>,
    pub categorized: Option<bool>,
    pub hidden: Option<bool>,
    pub responses_only: Option<bool>,
    /// Width in characters (DXL width).
    pub width: Option<f64>,
    /// Other DXL <column> attributes (null removes).
    #[serde(default)]
    pub attributes: BTreeMap<String, Option<String>>,
}

fn validate_column(p: &ColumnProps, location: &str) -> Result<()> {
    if p.field.is_some() && p.formula.is_some() {
        return Err(DominoError::invalid("give field or formula, not both"));
    }
    if let Some(s) = &p.sort {
        check_enum(s, &["ascending", "descending", "none"], "sort")?;
    }
    check_attrs(p.attributes.keys(), COLUMN_ATTRS, "column")?;
    if let Some(f) = p.formula.as_deref().filter(|f| !f.trim().is_empty()) {
        check_formula(f, location)?;
    }
    Ok(())
}

fn apply_column(c: &mut Elem, p: &ColumnProps) {
    if let Some(t) = &p.title {
        match c.child_mut("columnheader") {
            Some(h) => h.set_attr("title", Some(t.clone())),
            None => c.insert_ordered(Elem::new("columnheader").with_attr("title", t.clone()), order::COLUMN),
        }
    }
    if let Some(f) = &p.field {
        c.set_attr("itemname", Some(f.clone()));
        c.remove_children(|x| x.name == "code" && x.attr("event") == Some("value"));
    }
    if let Some(f) = &p.formula {
        c.upsert(code("value", "formula", f), |x| x.attr("event") == Some("value"), order::COLUMN);
    }
    if let Some(n) = &p.item_name {
        c.set_attr("itemname", Some(n.clone()));
    }
    if let Some(s) = &p.sort {
        c.set_attr("sort", (s != "none").then(|| s.clone()));
    }
    for (k, v) in [("categorized", p.categorized), ("hidden", p.hidden), ("responsesonly", p.responses_only)] {
        if let Some(b) = v {
            c.set_attr(k, Some(bool_str(b)));
        }
    }
    if let Some(w) = p.width {
        c.set_attr("width", Some(format!("{w:.4}")));
    }
    for (k, v) in &p.attributes {
        c.set_attr(k, v.clone());
    }
}

/// Picks a column by 1-based index ("3") or by title / programmatic name.
fn find_column<'a, 'i>(cols: &[roxmltree::Node<'a, 'i>], key: &str) -> Result<(usize, roxmltree::Node<'a, 'i>)> {
    if let Ok(i) = key.trim().parse::<usize>() {
        return cols.get(i.wrapping_sub(1)).map(|n| (i - 1, *n)).ok_or_else(|| DominoError::new(ErrorCode::ItemNotFound, format!("the view has {} columns; there is no column {i}", cols.len())));
    }
    let title = |n: &roxmltree::Node| n.children().find(|c| c.has_tag_name("columnheader")).and_then(|h| h.attribute("title")).map(str::to_string);
    let hits: Vec<(usize, roxmltree::Node)> = cols
        .iter()
        .enumerate()
        .filter(|(_, n)| n.attribute("itemname").is_some_and(|x| x.eq_ignore_ascii_case(key)) || n.attribute("name").is_some_and(|x| x.eq_ignore_ascii_case(key)) || title(n).is_some_and(|t| t.eq_ignore_ascii_case(key)))
        .map(|(i, n)| (i, *n))
        .collect();
    match hits.as_slice() {
        [one] => Ok(*one),
        [] => Err(DominoError::new(ErrorCode::ItemNotFound, format!("no column with title or programmatic name '{key}'"))),
        _ => Err(DominoError::invalid(format!("'{key}' matches {} columns; use the column number", hits.len()))),
    }
}

fn view_target<'a>(database_path: &'a str, view: &'a Option<String>, design_type: Option<DesignType>, unid: &'a Option<String>, note_id: &'a Option<String>) -> Target<'a> {
    Target { database_path, default_type: DesignType::View, allowed: VIEW_TYPES, name: view.as_ref(), design_type, unid: unid.as_ref(), note_id: note_id.as_ref() }
}

fn columns_out(dxl: &str, out: &mut StructureWriteResult) -> Result<Vec<ColumnInfo>> {
    let v = structure::view(dxl)?;
    out.columns = Some(v.columns.clone());
    Ok(v.columns)
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AddColumnArgs {
    pub database_path: String,
    pub view: Option<String>,
    pub design_type: Option<DesignType>,
    pub unid: Option<String>,
    pub note_id: Option<String>,
    pub column: ColumnProps,
    /// 1-based position of the new column (default: last).
    pub position: Option<usize>,
    pub expected_revision: Option<String>,
    #[serde(default)]
    pub dry_run: bool,
    pub snapshot: Option<bool>,
}

pub fn add_column(s: &mut Session, a: AddColumnArgs) -> Result<StructureWriteResult> {
    validate_column(&a.column, "new column")?;
    if a.column.field.is_none() && a.column.formula.is_none() {
        return Err(DominoError::invalid("give column.field (show an item) or column.formula"));
    }
    let t = view_target(&a.database_path, &a.view, a.design_type, &a.unid, &a.note_id);
    let safety = Safety { expected_revision: a.expected_revision.as_ref(), dry_run: a.dry_run, snapshot: a.snapshot, compile_lotusscript: true };
    let props = a.column.clone();
    let position = a.position;
    let want_title = a.column.title.clone();
    run_edit(
        s,
        t,
        safety,
        "before view_add_column",
        move |_, _, dxl| {
            let doc = dxledit::parse(dxl)?;
            let cols = structure::column_nodes(&doc);
            let names: Vec<String> = cols.iter().filter_map(|c| c.attribute("itemname").map(str::to_lowercase)).collect();
            let mut p = props.clone();
            let item = p.item_name.clone().or_else(|| p.field.clone()).unwrap_or_else(|| (1..).map(|i| format!("${i}")).find(|n| !names.contains(&n.to_lowercase())).unwrap());
            if p.item_name.is_some() && names.contains(&item.to_lowercase()) {
                return Err(DominoError::new(ErrorCode::InvalidParameter, format!("a column with programmatic name '{item}' already exists")));
            }
            p.item_name = Some(item);
            let mut c = Elem::new("column").with_attr("resizable", "true").with_attr("separatemultiplevalues", "false").with_attr("sortnoaccent", "true").with_attr("sortnocase", "true");
            if p.width.is_none() {
                p.width = Some(10.0);
            }
            if p.title.is_none() {
                p.title = Some(String::new());
            }
            apply_column(&mut c, &p);
            let root = doc.root_element();
            let at = match position {
                Some(0) => return Err(DominoError::invalid("position is 1-based")),
                Some(i) if i <= cols.len() => cols[i - 1].range().start,
                Some(i) if i > cols.len() + 1 => return Err(DominoError::invalid(format!("the view has {} columns; position can be at most {}", cols.len(), cols.len() + 1))),
                _ => dxledit::insertion_point(dxl, root, "column", order::VIEW),
            };
            let mut edits = Edits::default();
            edits.insert(at, c.render());
            Ok(Edited { dxl: edits.apply(dxl)?, drop_items: vec![], warnings: vec![], lotusscript: false })
        },
        move |dxl, out| {
            let cols = columns_out(dxl, out)?;
            let idx = position.unwrap_or(cols.len()).min(cols.len());
            let c = cols.get(idx.saturating_sub(1)).cloned();
            let ok = c.as_ref().is_some_and(|c| want_title.as_ref().is_none_or(|t| c.title.as_deref().unwrap_or("") == t));
            out.column = c;
            Ok(ok)
        },
    )
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateColumnArgs {
    pub database_path: String,
    pub view: Option<String>,
    pub design_type: Option<DesignType>,
    pub unid: Option<String>,
    pub note_id: Option<String>,
    /// Column number (1-based), title or programmatic name.
    pub column: String,
    pub changes: ColumnProps,
    pub expected_revision: Option<String>,
    #[serde(default)]
    pub dry_run: bool,
    pub snapshot: Option<bool>,
}

pub fn update_column(s: &mut Session, a: UpdateColumnArgs) -> Result<StructureWriteResult> {
    validate_column(&a.changes, &format!("column '{}'", a.column))?;
    let t = view_target(&a.database_path, &a.view, a.design_type, &a.unid, &a.note_id);
    let safety = Safety { expected_revision: a.expected_revision.as_ref(), dry_run: a.dry_run, snapshot: a.snapshot, compile_lotusscript: true };
    let key = a.column.clone();
    let changes = a.changes.clone();
    let vchanges = a.changes.clone();
    let index = std::rc::Rc::new(std::cell::Cell::new(0usize));
    let vindex = index.clone();
    run_edit(
        s,
        t,
        safety,
        "before view_update_column",
        move |_, _, dxl| {
            let doc = dxledit::parse(dxl)?;
            let cols = structure::column_nodes(&doc);
            let (i, node) = find_column(&cols, &key)?;
            if node.has_tag_name("sharedcolumnref") {
                return Err(DominoError::unsupported("this is a shared column; change the shared column element (design_type shared_column)"));
            }
            index.set(i);
            let mut c = Elem::from_node(node);
            apply_column(&mut c, &changes);
            let mut edits = Edits::default();
            edits.replace(node.range(), c.render());
            Ok(Edited { dxl: edits.apply(dxl)?, drop_items: vec![], warnings: vec![], lotusscript: false })
        },
        move |dxl, out| {
            let cols = columns_out(dxl, out)?;
            let c = cols.get(vindex.get()).cloned();
            let ok = c.as_ref().is_some_and(|c| {
                vchanges.title.as_ref().is_none_or(|t| c.title.as_deref().unwrap_or("") == t)
                    && vchanges.formula.as_ref().is_none_or(|f| c.formula.as_deref().map(str::trim_end) == Some(f.trim_end()))
                    && vchanges.field.as_ref().is_none_or(|f| c.field.as_deref() == Some(f.as_str()))
                    && vchanges.categorized.is_none_or(|b| c.categorized == b)
                    && vchanges.hidden.is_none_or(|b| c.hidden == b)
            });
            out.column = c;
            Ok(ok)
        },
    )
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RemoveColumnArgs {
    pub database_path: String,
    pub view: Option<String>,
    pub design_type: Option<DesignType>,
    pub unid: Option<String>,
    pub note_id: Option<String>,
    /// Column number (1-based), title or programmatic name.
    pub column: String,
    pub expected_revision: Option<String>,
    #[serde(default)]
    pub dry_run: bool,
    pub snapshot: Option<bool>,
}

pub fn remove_column(s: &mut Session, a: RemoveColumnArgs) -> Result<StructureWriteResult> {
    let t = view_target(&a.database_path, &a.view, a.design_type, &a.unid, &a.note_id);
    let safety = Safety { expected_revision: a.expected_revision.as_ref(), dry_run: a.dry_run, snapshot: a.snapshot, compile_lotusscript: true };
    let key = a.column.clone();
    let count = std::rc::Rc::new(std::cell::Cell::new(0usize));
    let vcount = count.clone();
    run_edit(
        s,
        t,
        safety,
        "before view_remove_column",
        move |_, _, dxl| {
            let doc = dxledit::parse(dxl)?;
            let cols = structure::column_nodes(&doc);
            let (_, node) = find_column(&cols, &key)?;
            count.set(cols.len());
            let mut edits = Edits::default();
            edits.remove(node.range());
            Ok(Edited { dxl: edits.apply(dxl)?, drop_items: vec![], warnings: vec!["other columns that re-sort to or depend on this column's position are not adjusted".into()], lotusscript: false })
        },
        move |dxl, out| Ok(columns_out(dxl, out)?.len() + 1 == vcount.get()),
    )
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReorderColumnsArgs {
    pub database_path: String,
    pub view: Option<String>,
    pub design_type: Option<DesignType>,
    pub unid: Option<String>,
    pub note_id: Option<String>,
    /// Every column exactly once, in the new order (column numbers as they are now, titles or
    /// programmatic names).
    pub order: Vec<String>,
    pub expected_revision: Option<String>,
    #[serde(default)]
    pub dry_run: bool,
    pub snapshot: Option<bool>,
}

pub fn reorder_columns(s: &mut Session, a: ReorderColumnsArgs) -> Result<StructureWriteResult> {
    let t = view_target(&a.database_path, &a.view, a.design_type, &a.unid, &a.note_id);
    let safety = Safety { expected_revision: a.expected_revision.as_ref(), dry_run: a.dry_run, snapshot: a.snapshot, compile_lotusscript: true };
    let keys = a.order.clone();
    let expected = std::rc::Rc::new(std::cell::RefCell::new(Vec::<Option<String>>::new()));
    let vexpected = expected.clone();
    run_edit(
        s,
        t,
        safety,
        "before view_reorder_columns",
        move |_, _, dxl| {
            let doc = dxledit::parse(dxl)?;
            let cols = structure::column_nodes(&doc);
            if keys.len() != cols.len() {
                return Err(DominoError::invalid(format!("order lists {} columns; the view has {}", keys.len(), cols.len())));
            }
            let mut picked = Vec::new();
            for k in &keys {
                let (i, _) = find_column(&cols, k)?;
                if picked.contains(&i) {
                    return Err(DominoError::invalid(format!("column '{k}' is listed twice")));
                }
                picked.push(i);
            }
            // Columns are contiguous siblings (possibly with whitespace); rewrite that span.
            let span = cols[0].range().start..cols[cols.len() - 1].range().end;
            let text: String = picked.iter().map(|&i| &dxl[cols[i].range()]).collect::<Vec<_>>().join("");
            *expected.borrow_mut() = picked.iter().map(|&i| cols[i].attribute("itemname").or(cols[i].attribute("name")).map(str::to_string)).collect();
            let between_ok = cols.windows(2).all(|w| dxl[w[0].range().end..w[1].range().start].trim().is_empty());
            if !between_ok {
                return Err(DominoError::unsupported("columns are interleaved with other elements; reorder them with design_update instead"));
            }
            let mut edits = Edits::default();
            edits.replace(span, text);
            Ok(Edited { dxl: edits.apply(dxl)?, drop_items: vec![], warnings: vec!["column-number references (resort2column, @DbColumn/@DbLookup column numbers in other elements) are not adjusted".into()], lotusscript: false })
        },
        move |dxl, out| {
            let cols = columns_out(dxl, out)?;
            let got: Vec<Option<String>> = cols.iter().map(|c| c.item_name.clone()).collect();
            Ok(got == *vexpected.borrow())
        },
    )
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SelectionArgs {
    pub database_path: String,
    pub view: Option<String>,
    pub design_type: Option<DesignType>,
    pub unid: Option<String>,
    pub note_id: Option<String>,
    /// Selection formula, e.g. SELECT Form = "Customer" (syntax-checked with NSFFormulaCompile).
    pub formula: String,
    pub expected_revision: Option<String>,
    #[serde(default)]
    pub dry_run: bool,
    pub snapshot: Option<bool>,
}

pub fn update_selection(s: &mut Session, a: SelectionArgs) -> Result<StructureWriteResult> {
    if a.formula.trim().is_empty() {
        return Err(DominoError::invalid("formula must not be empty (use SELECT @All to select every document)"));
    }
    check_formula(&a.formula, "selection formula")?;
    let t = view_target(&a.database_path, &a.view, a.design_type, &a.unid, &a.note_id);
    let safety = Safety { expected_revision: a.expected_revision.as_ref(), dry_run: a.dry_run, snapshot: a.snapshot, compile_lotusscript: true };
    let (formula, vformula) = (a.formula.clone(), a.formula.clone());
    run_edit(
        s,
        t,
        safety,
        "before view_update_selection_formula",
        move |_, _, dxl| {
            let doc = dxledit::parse(dxl)?;
            let root = doc.root_element();
            let mut edits = Edits::default();
            match root.children().find(|c| c.has_tag_name("code") && c.attribute("event") == Some("selection")) {
                Some(node) => {
                    let mut c = Elem::from_node(node);
                    c.remove_children(|x| matches!(x.name.as_str(), "formula" | "simpleaction"));
                    c.children.push(Part::Elem(Elem::new("formula").with_text(formula.clone())));
                    edits.replace(node.range(), c.render());
                }
                None => edits.insert(dxledit::insertion_point(dxl, root, "code", order::VIEW), code("selection", "formula", &formula).render()),
            }
            Ok(Edited { dxl: edits.apply(dxl)?, drop_items: vec![], warnings: vec![], lotusscript: false })
        },
        move |dxl, out| {
            let v = structure::view(dxl)?;
            let ok = v.selection_formula.as_deref().map(str::trim_end) == Some(vformula.trim_end());
            out.selection_formula = v.selection_formula;
            Ok(ok)
        },
    )
}
