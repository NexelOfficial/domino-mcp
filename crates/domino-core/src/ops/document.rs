//! Document operations: read, create, update, delete, items, attachments, compute with form.
//!
//! Writes open notes with `OPEN_RAW_MIME` so MIME documents are saved unchanged instead of
//! being converted to rich text. Readers/Authors items keep their flags when rewritten, and
//! removing those flags (or the items) requires `confirm_security_change`. Saves are never
//! retried; a lost server connection during a save is reported as `OUTCOME_UNKNOWN`.

use std::collections::{BTreeMap, HashMap};
use std::ffi::c_void;
use std::path::{Path, PathBuf};

use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::database::Database;
use crate::design::element::{self, DesignEntry, SignatureInfo};
use crate::error::{DominoError, ErrorCode, Result, check};
use crate::item::{self, DecodeOptions, FileObjectInfo, ItemData, ItemRef, ItemValue, SECURITY_FLAGS};
use crate::lmbcs::{from_lmbcs, to_lmbcs_z};
use crate::note::{Note, NoteRef, NoteSummary};
use crate::runtime::api;
use crate::util::{note_id_hex, parse_unid, unid_hex};
use crate::{Access, Session};

/// Items maintained by Domino itself or by dedicated tools.
const RESERVED_ITEMS: &[(&str, &str)] = &[
    ("$FILE", "use the document attachment tools"),
    ("$Revisions", "maintained by Domino on save"),
    ("$UpdatedBy", "maintained by Domino on save"),
    ("$Signature", "use the signing tools"),
    ("$Seal", "encryption data is maintained by Domino"),
    ("$SealData", "encryption data is maintained by Domino"),
];

#[derive(Debug, Clone, Copy, Default, Deserialize, schemars::JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ItemFormat {
    /// Item name -> plain JSON value (text, number, list, ISO date-time string).
    #[default]
    Simple,
    /// List of items with native type, flags, size and a typed value.
    Typed,
}

// ---------------------------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GetArgs {
    /// Target database (`apps/crm.nsf` or `Server/Org!!apps/crm.nsf`).
    pub database_path: String,
    /// NoteID as hex, e.g. `000012FA`. Provide `note_id` or `unid`.
    pub note_id: Option<String>,
    /// Universal ID (32 hex digits). Provide `note_id` or `unid`.
    pub unid: Option<String>,
    /// Only return these items (case-insensitive names). Omit for all items.
    pub items: Option<Vec<String>>,
    /// `simple` (default) or `typed`.
    #[serde(default)]
    pub format: ItemFormat,
    /// Typed format: include the exact rich text CD records as base64.
    #[serde(default)]
    pub include_raw_rich_text: bool,
    /// Return MIME parts unconverted instead of as rich text.
    #[serde(default)]
    pub raw_mime: bool,
    /// Items larger than this many bytes are returned without their value.
    pub max_value_bytes: Option<usize>,
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct DocumentData {
    #[serde(flatten)]
    pub summary: NoteSummary,
    pub form: Option<String>,
    pub is_response: bool,
    pub parent_unid: Option<String>,
    /// Union of all Readers items (empty: no read restriction beyond the ACL).
    pub readers: Vec<String>,
    /// Union of all Authors items.
    pub authors: Vec<String>,
    pub attachments: Vec<FileObjectInfo>,
    /// `simple`: object of item name -> value. `typed`: array of items.
    pub items: Value,
}

struct ReadOptions<'a> {
    names: Option<&'a [String]>,
    format: ItemFormat,
    decode: DecodeOptions,
}

fn read_document(note: &Note, o: &ReadOptions) -> DocumentData {
    let h = note.handle();
    let all = note.items();
    let wanted = |name: &str| o.names.is_none_or(|ns| ns.iter().any(|n| n.eq_ignore_ascii_case(name)));
    let mut readers = Vec::new();
    let mut authors = Vec::new();
    let mut attachments = Vec::new();
    let mut form = None;
    let mut parent_unid = None;
    for i in &all {
        let f = i.flags as u32;
        if f & domino_sys::ITEM_READERS != 0 {
            readers.extend(i.decode(h).as_list());
        }
        if f & domino_sys::ITEM_READWRITERS != 0 {
            authors.extend(i.decode(h).as_list());
        }
        if let Some(fo) = item::file_object(i) {
            attachments.push(fo);
        }
        if form.is_none() && i.name.eq_ignore_ascii_case("Form") {
            form = i.decode(h).as_text(", ");
        }
        if parent_unid.is_none() && i.name.eq_ignore_ascii_case("$REF") {
            if let ItemValue::NoteRefList { value } = i.decode(h) {
                parent_unid = value.into_iter().next();
            }
        }
    }
    readers.dedup();
    authors.dedup();
    let items = match o.format {
        ItemFormat::Simple => {
            let mut m = Map::new();
            for i in all.iter().filter(|i| wanted(&i.name)) {
                if i.data_type as u32 == domino_sys::TYPE_OBJECT && i.name.eq_ignore_ascii_case("$FILE") {
                    continue;
                }
                if m.contains_key(&i.name) {
                    continue;
                }
                m.insert(i.name.clone(), item::decode_with(i, h, &o.decode).to_simple());
            }
            Value::Object(m)
        }
        ItemFormat::Typed => {
            let v: Vec<ItemData> = all.iter().filter(|i| wanted(&i.name)).map(|i| ItemData::from_ref(i, h, &o.decode)).collect();
            serde_json::to_value(v).unwrap_or(Value::Null)
        }
    };
    DocumentData {
        summary: note.summary(),
        form,
        is_response: parent_unid.is_some(),
        parent_unid,
        readers,
        authors,
        attachments,
        items,
    }
}

fn open_flags(raw_mime: bool) -> u32 {
    if raw_mime { domino_sys::OPEN_RAW_MIME } else { 0 }
}

pub fn get(s: &mut Session, a: GetArgs) -> Result<DocumentData> {
    let r = NoteRef::from_args(a.note_id.as_deref(), a.unid.as_deref())?;
    let o = ReadOptions {
        names: a.items.as_deref(),
        format: a.format,
        decode: DecodeOptions { include_raw_rich_text: a.include_raw_rich_text, max_value_bytes: a.max_value_bytes },
    };
    s.with_db(&a.database_path, Access::Read, |_, db| {
        let note = Note::open(db, &r, open_flags(a.raw_mime))?;
        Ok(read_document(&note, &o))
    })
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GetManyArgs {
    pub database_path: String,
    /// NoteIDs (hex).
    #[serde(default)]
    pub note_ids: Vec<String>,
    /// UNIDs.
    #[serde(default)]
    pub unids: Vec<String>,
    /// Only return these items. Omit for all items.
    pub items: Option<Vec<String>>,
    #[serde(default)]
    pub format: ItemFormat,
    pub max_value_bytes: Option<usize>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ManyEntry {
    pub requested: String,
    pub document: Option<DocumentData>,
    pub error: Option<DominoError>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct GetManyResult {
    pub found: usize,
    pub failed: usize,
    pub results: Vec<ManyEntry>,
}

pub fn get_many(s: &mut Session, a: GetManyArgs) -> Result<GetManyResult> {
    let total = a.note_ids.len() + a.unids.len();
    let max = s.config.query.max_limit;
    if total == 0 {
        return Err(DominoError::invalid("provide note_ids and/or unids"));
    }
    if total > max {
        return Err(DominoError::invalid(format!("at most {max} documents per request (query.max_limit)")));
    }
    let o = ReadOptions {
        names: a.items.as_deref(),
        format: a.format,
        decode: DecodeOptions { include_raw_rich_text: false, max_value_bytes: a.max_value_bytes },
    };
    s.with_db(&a.database_path, Access::Read, |_, db| {
        let mut results = Vec::with_capacity(total);
        let refs = a
            .note_ids
            .iter()
            .map(|id| (id.clone(), NoteRef::from_args(Some(id), None)))
            .chain(a.unids.iter().map(|u| (u.clone(), NoteRef::from_args(None, Some(u)))));
        for (requested, r) in refs {
            let entry = match r.and_then(|r| Note::open(db, &r, 0)) {
                Ok(note) => ManyEntry { requested, document: Some(read_document(&note, &o)), error: None },
                Err(e) if e.code == ErrorCode::ServerUnavailable => return Err(e),
                Err(e) => ManyEntry { requested, document: None, error: Some(e) },
            };
            results.push(entry);
        }
        let found = results.iter().filter(|e| e.document.is_some()).count();
        Ok(GetManyResult { found, failed: results.len() - found, results })
    })
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListItemsArgs {
    pub database_path: String,
    pub note_id: Option<String>,
    pub unid: Option<String>,
    /// Include decoded values (default false: names, types, flags and sizes only).
    #[serde(default)]
    pub include_values: bool,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ItemInfo {
    pub name: String,
    pub native_type: &'static str,
    pub type_code: u16,
    pub flags: Vec<String>,
    pub size: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ListItemsResult {
    #[serde(flatten)]
    pub summary: NoteSummary,
    pub count: usize,
    pub items: Vec<ItemInfo>,
}

pub fn list_items(s: &mut Session, a: ListItemsArgs) -> Result<ListItemsResult> {
    let r = NoteRef::from_args(a.note_id.as_deref(), a.unid.as_deref())?;
    s.with_db(&a.database_path, Access::Read, |_, db| {
        let note = Note::open(db, &r, domino_sys::OPEN_RAW_MIME)?;
        let items: Vec<ItemInfo> = note
            .items()
            .iter()
            .map(|i| ItemInfo {
                name: i.name.clone(),
                native_type: item::type_name(i.data_type),
                type_code: i.data_type,
                flags: i.flag_names(),
                size: i.size(),
                value: a.include_values.then(|| i.decode(note.handle()).to_simple()),
            })
            .collect();
        Ok(ListItemsResult { summary: note.summary(), count: items.len(), items })
    })
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GetItemArgs {
    pub database_path: String,
    pub note_id: Option<String>,
    pub unid: Option<String>,
    /// Item name (case-insensitive).
    pub name: String,
    /// Include the exact rich text CD records as base64 (can be written back unchanged).
    #[serde(default)]
    pub include_raw_rich_text: bool,
    #[serde(default)]
    pub raw_mime: bool,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct GetItemResult {
    #[serde(flatten)]
    pub summary: NoteSummary,
    /// Every item with this name (normally one; rich text and attachments can span several).
    pub items: Vec<ItemData>,
}

pub fn get_item(s: &mut Session, a: GetItemArgs) -> Result<GetItemResult> {
    let r = NoteRef::from_args(a.note_id.as_deref(), a.unid.as_deref())?;
    let opts = DecodeOptions { include_raw_rich_text: a.include_raw_rich_text, max_value_bytes: None };
    s.with_db(&a.database_path, Access::Read, |_, db| {
        let note = Note::open(db, &r, open_flags(a.raw_mime))?;
        let items: Vec<ItemData> = note.items_named(&a.name).iter().map(|i| ItemData::from_ref(i, note.handle(), &opts)).collect();
        if items.is_empty() {
            return Err(item_not_found(&a.name));
        }
        Ok(GetItemResult { summary: note.summary(), items })
    })
}

fn item_not_found(name: &str) -> DominoError {
    DominoError::new(ErrorCode::ItemNotFound, format!("item '{name}' does not exist on this document"))
}

// ---------------------------------------------------------------------------------------------
// Writing helpers
// ---------------------------------------------------------------------------------------------

fn open_for_write(db: &Database, r: &NoteRef) -> Result<Note> {
    let note = Note::open(db, r, domino_sys::OPEN_RAW_MIME)?;
    ensure_document(&note)?;
    Ok(note)
}

fn ensure_document(note: &Note) -> Result<()> {
    let class = note.class() as u32 & !domino_sys::NOTE_CLASS_DEFAULT;
    if class != domino_sys::NOTE_CLASS_DOCUMENT {
        return Err(DominoError::invalid(format!(
            "note {} is a design note (class 0x{class:04X}); use the design tools to change it",
            note_id_hex(note.id())
        )));
    }
    Ok(())
}

/// A design note opened for a raw item write (`[features].raw_design_writes`).
struct RawDesignTarget {
    entry: DesignEntry,
    signature_before: SignatureInfo,
    snapshot_id: Option<String>,
}

/// Opens the target of a single-item write. Documents are always allowed. Design notes only
/// with `[features].raw_design_writes` (and `design_writes`); they are snapshotted first
/// (per `[snapshots]`) after the revision check. ACL and other non-design notes are refused.
fn open_item_target(s: &Session, db: &Database, r: &NoteRef, expected_revision: Option<&str>, path: &str, reason: &str) -> Result<(Note, Option<RawDesignTarget>)> {
    let note = Note::open(db, r, domino_sys::OPEN_RAW_MIME)?;
    if ensure_document(&note).is_ok() {
        check_revision(&note, expected_revision)?;
        return Ok((note, None));
    }
    let class = note.class() as u32 & !domino_sys::NOTE_CLASS_DEFAULT;
    if !element::is_design_class(note.class()) || class & (domino_sys::NOTE_CLASS_ACL | domino_sys::NOTE_CLASS_REPLFORMULA) != 0 {
        return Err(DominoError::invalid(format!(
            "note {} (class 0x{class:04X}) is neither a document nor a design element",
            note_id_hex(note.id())
        )));
    }
    for (on, key) in [(s.config.features.raw_design_writes, "raw_design_writes"), (s.config.features.design_writes, "design_writes")] {
        if !on {
            return Err(DominoError::new(
                ErrorCode::FeatureDisabled,
                format!(
                    "note {} is a design note; change it with the design tools, or enable [features].{key} for raw item writes on design notes",
                    note_id_hex(note.id())
                ),
            ));
        }
    }
    check_revision(&note, expected_revision)?;
    let entry = element::entry(&note);
    let snapshot_id = super::design::maybe_snapshot(s, db, path, std::slice::from_ref(&entry), reason, None)?;
    let signature_before = element::signature(&note);
    Ok((note, Some(RawDesignTarget { entry, signature_before, snapshot_id })))
}

/// Result warnings for a raw design write, from the stored note.
fn raw_design_warnings(db: &Database, id: u32, t: &RawDesignTarget) -> Result<Vec<String>> {
    let after = Note::open(db, &NoteRef::Id(id), domino_sys::OPEN_RAW_MIME)?;
    let mut w = vec![format!(
        "raw item write on {} '{}': no validation, compilation or design-cache refresh was done",
        t.entry.design_type, t.entry.name
    )];
    w.extend(element::signature_warning(&t.entry.name, &t.signature_before, &element::signature(&after)));
    Ok(w)
}

fn check_revision(note: &Note, expected: Option<&str>) -> Result<()> {
    if let Some(exp) = expected {
        let current = note.revision();
        if !current.eq_ignore_ascii_case(exp.trim()) {
            return Err(DominoError::new(
                ErrorCode::RevisionConflict,
                format!("document was changed since revision {exp}; current revision is {current}"),
            )
            .with_details(serde_json::json!({ "expected_revision": exp, "current_revision": current })));
        }
    }
    Ok(())
}

/// Saves a note. Never retried; a connection loss during the save leaves the outcome unknown.
fn save(note: &Note) -> Result<()> {
    note.update(0).map_err(outcome_unknown_on_disconnect)
}

fn outcome_unknown_on_disconnect(e: DominoError) -> DominoError {
    if e.code == ErrorCode::ServerUnavailable {
        DominoError {
            code: ErrorCode::OutcomeUnknown,
            message: format!(
                "the server connection failed during a write, so it is unknown whether the change was saved; \
                 read the document again before retrying ({})",
                e.message
            ),
            retryable: false,
            ..e
        }
    } else {
        e
    }
}

fn validate_item_name(name: &str) -> Result<()> {
    if name.is_empty() || name.len() > 255 || name.chars().any(|c| c.is_control()) {
        return Err(DominoError::invalid(format!("invalid item name '{name}'")));
    }
    if let Some((n, why)) = RESERVED_ITEMS.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)) {
        return Err(DominoError::invalid(format!("item '{n}' cannot be written directly: {why}")));
    }
    Ok(())
}

const PRESERVED_FLAGS: u16 = (domino_sys::ITEM_NAMES
    | domino_sys::ITEM_READERS
    | domino_sys::ITEM_READWRITERS
    | domino_sys::ITEM_PROTECTED
    | domino_sys::ITEM_SIGN
    | domino_sys::ITEM_SEAL) as u16;

fn security_guard(name: &str, old: u16, new: u16, confirmed: bool) -> Result<()> {
    let lost = old & SECURITY_FLAGS & !new;
    if lost != 0 && !confirmed {
        return Err(DominoError::invalid(format!(
            "item '{name}' is a Readers/Authors item; this change removes that role and changes who can read or edit \
             the document. Pass confirm_security_change: true to do this deliberately"
        )));
    }
    Ok(())
}

/// Writes one item, replacing every existing item of that name.
fn write_item(note: &Note, name: &str, value: &ItemValue, explicit_flags: Option<u16>, confirmed: bool) -> Result<()> {
    validate_item_name(name)?;
    let existing = note.items_named(name).first().map(|i| i.flags);
    let flags = match explicit_flags {
        Some(f) => f | value.role_flags(),
        None => {
            let preserved = existing.unwrap_or(0) & PRESERVED_FLAGS;
            (value.default_flags() & domino_sys::ITEM_SUMMARY as u16) | preserved | value.role_flags()
        }
    };
    if let Some(old) = existing {
        security_guard(name, old, flags, confirmed)?;
    }
    match value {
        ItemValue::RichText { raw_base64: None, text } => {
            note.delete_items(name)?;
            item::write_rich_text(note.handle(), name, text)
        }
        _ => note.set_value(name, value, flags),
    }
}

fn remove_item_checked(note: &Note, name: &str, confirmed: bool) -> Result<usize> {
    if let Some((n, why)) = RESERVED_ITEMS.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)) {
        return Err(DominoError::invalid(format!("item '{n}' cannot be removed directly: {why}")));
    }
    if let Some(old) = note.items_named(name).first().map(|i| i.flags) {
        security_guard(name, old, 0, confirmed)?;
    }
    note.delete_items(name)
}

fn parse_item_values(items: &Map<String, Value>) -> Result<Vec<(String, ItemValue)>> {
    items
        .iter()
        .map(|(k, v)| {
            ItemValue::from_simple(v)
                .map(|iv| (k.clone(), iv))
                .map_err(|e| DominoError::invalid(format!("item '{k}': {}", e.message)))
        })
        .collect()
}

fn parse_item_flags(m: &BTreeMap<String, Vec<String>>) -> Result<HashMap<String, u16>> {
    m.iter().map(|(k, v)| Ok((k.to_lowercase(), item::parse_flags(v)?))).collect()
}

fn apply_items(
    note: &Note,
    values: &[(String, ItemValue)],
    flags: &HashMap<String, u16>,
    confirmed: bool,
) -> Result<Vec<String>> {
    let mut written = Vec::new();
    for (name, value) in values {
        write_item(note, name, value, flags.get(&name.to_lowercase()).copied(), confirmed)?;
        written.push(name.clone());
    }
    Ok(written)
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct WriteResult {
    #[serde(flatten)]
    pub summary: NoteSummary,
    pub items_written: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub items_removed: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub items_not_found: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compute_with_form: Option<ComputeResult>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    /// Snapshot taken before a raw item write on a design note.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot_id: Option<String>,
}

// ---------------------------------------------------------------------------------------------
// Create / update / delete
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateArgs {
    pub database_path: String,
    /// Value of the `Form` item.
    pub form: Option<String>,
    /// Item name -> value. Plain JSON infers the type: string -> text, number -> number,
    /// array of strings -> text list, array of numbers -> number list. Typed values use an
    /// object with `type`: `{"type":"datetime","value":"2025-01-31T09:00:00Z"}`,
    /// `{"type":"datetime_list","value":[...]}`, `{"type":"names"|"readers"|"authors","value":[...]}`,
    /// `{"type":"rich_text","text":"..."}`, `{"type":"rich_text","raw_base64":"..."}`.
    #[serde(default)]
    pub items: Map<String, Value>,
    /// Optional explicit flags per item name: summary, names, readers, authors, protected,
    /// sign (part of the signature), seal (encrypted when the document is encrypted). Replaces the default flags for that item.
    #[serde(default)]
    pub item_flags: BTreeMap<String, Vec<String>>,
    /// Makes the new document a response to this parent document (writes `$REF`).
    pub parent_unid: Option<String>,
    /// Run the form's default value, translation, validation and computed field formulas
    /// before saving. The document is not saved when validation fails.
    #[serde(default)]
    pub compute_with_form: bool,
}

pub fn create(s: &mut Session, a: CreateArgs) -> Result<WriteResult> {
    let mut values = parse_item_values(&a.items)?;
    if let Some(form) = &a.form {
        if a.items.keys().any(|k| k.eq_ignore_ascii_case("Form")) {
            return Err(DominoError::invalid("give the form either as `form` or as an item, not both"));
        }
        values.insert(0, ("Form".into(), ItemValue::Text { value: form.clone() }));
    }
    let flags = parse_item_flags(&a.item_flags)?;
    let parent = a
        .parent_unid
        .as_deref()
        .map(|u| parse_unid(u).ok_or_else(|| DominoError::invalid(format!("invalid parent_unid '{u}'"))))
        .transpose()?;
    s.with_db(&a.database_path, Access::Write, |_, db| {
        if let Some(p) = parent {
            // The parent must exist and be readable.
            let pn = Note::open(db, &NoteRef::Unid(p), 0)?;
            ensure_document(&pn)?;
        }
        let note = Note::create(db)?;
        let written = apply_items(&note, &values, &flags, true)?;
        if let Some(p) = parent {
            note.set_value("$REF", &ItemValue::NoteRefList { value: vec![unid_hex(&p)] }, domino_sys::ITEM_SUMMARY as u16)?;
        }
        let cwf = if a.compute_with_form { Some(compute(&note)?) } else { None };
        if let Some(c) = &cwf {
            if !c.valid {
                return Err(validation_failed(c));
            }
        }
        save(&note)?;
        Ok(WriteResult {
            summary: note.summary(),
            items_written: written,
            items_removed: vec![],
            items_not_found: vec![],
            compute_with_form: cwf,
            warnings: vec![],
            snapshot_id: None,
        })
    })
}

fn validation_failed(c: &ComputeResult) -> DominoError {
    let first = c.errors.first().map(|e| e.message.clone()).unwrap_or_default();
    DominoError::invalid(format!("form validation failed ({} error(s)): {first}; the document was not saved", c.errors.len()))
        .with_details(serde_json::to_value(&c.errors).unwrap_or(Value::Null))
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateArgs {
    pub database_path: String,
    pub note_id: Option<String>,
    pub unid: Option<String>,
    /// Fail with REVISION_CONFLICT unless the document still has this revision.
    pub expected_revision: Option<String>,
    /// Items to write (same value forms as document_create). Existing item flags such as
    /// Readers/Authors/Names are kept.
    #[serde(default)]
    pub items: Map<String, Value>,
    #[serde(default)]
    pub item_flags: BTreeMap<String, Vec<String>>,
    /// Items to delete.
    #[serde(default)]
    pub remove_items: Vec<String>,
    /// Required to remove or downgrade Readers/Authors items.
    #[serde(default)]
    pub confirm_security_change: bool,
    #[serde(default)]
    pub compute_with_form: bool,
}

pub fn update(s: &mut Session, a: UpdateArgs) -> Result<WriteResult> {
    let r = NoteRef::from_args(a.note_id.as_deref(), a.unid.as_deref())?;
    let values = parse_item_values(&a.items)?;
    let flags = parse_item_flags(&a.item_flags)?;
    if values.is_empty() && a.remove_items.is_empty() && !a.compute_with_form {
        return Err(DominoError::invalid("nothing to change: give items, remove_items or compute_with_form"));
    }
    if let Some(dup) = a.remove_items.iter().find(|n| a.items.keys().any(|k| k.eq_ignore_ascii_case(n))) {
        return Err(DominoError::invalid(format!("item '{dup}' is both written and removed")));
    }
    s.with_db(&a.database_path, Access::Write, |_, db| {
        let note = open_for_write(db, &r)?;
        check_revision(&note, a.expected_revision.as_deref())?;
        let mut removed = Vec::new();
        let mut not_found = Vec::new();
        for name in &a.remove_items {
            if remove_item_checked(&note, name, a.confirm_security_change)? > 0 {
                removed.push(name.clone());
            } else {
                not_found.push(name.clone());
            }
        }
        let written = apply_items(&note, &values, &flags, a.confirm_security_change)?;
        let cwf = if a.compute_with_form { Some(compute(&note)?) } else { None };
        if let Some(c) = &cwf {
            if !c.valid {
                return Err(validation_failed(c));
            }
        }
        save(&note)?;
        Ok(WriteResult {
            summary: note.summary(),
            items_written: written,
            items_removed: removed,
            items_not_found: not_found,
            compute_with_form: cwf,
            warnings: vec![],
            snapshot_id: None,
        })
    })
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeleteArgs {
    pub database_path: String,
    pub note_id: Option<String>,
    pub unid: Option<String>,
    pub expected_revision: Option<String>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct DeleteResult {
    pub deleted: bool,
    pub note_id: String,
    pub unid: String,
}

pub fn delete(s: &mut Session, a: DeleteArgs) -> Result<DeleteResult> {
    let r = NoteRef::from_args(a.note_id.as_deref(), a.unid.as_deref())?;
    s.with_db(&a.database_path, Access::Write, |_, db| {
        let (id, unid) = {
            let note = open_for_write(db, &r)?;
            check_revision(&note, a.expected_revision.as_deref())?;
            (note.id(), note.unid())
        };
        // SAFETY: valid database handle; the note handle above is closed.
        check(unsafe { api().NSFNoteDeleteExtended(db.handle(), id, 0) }, || format!("cannot delete note {}", note_id_hex(id)))
            .map_err(outcome_unknown_on_disconnect)?;
        Ok(DeleteResult { deleted: true, note_id: note_id_hex(id), unid: unid_hex(&unid) })
    })
}

// ---------------------------------------------------------------------------------------------
// Single items
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetItemArgs {
    pub database_path: String,
    pub note_id: Option<String>,
    pub unid: Option<String>,
    pub name: String,
    /// Plain JSON or a typed value object (see document_create).
    pub value: Value,
    /// Explicit flags (summary, names, readers, authors, protected, sign, seal).
    /// Omit to keep the existing item's flags.
    pub flags: Option<Vec<String>>,
    pub expected_revision: Option<String>,
    #[serde(default)]
    pub confirm_security_change: bool,
}

pub fn set_item(s: &mut Session, a: SetItemArgs) -> Result<WriteResult> {
    let r = NoteRef::from_args(a.note_id.as_deref(), a.unid.as_deref())?;
    let value = ItemValue::from_simple(&a.value)?;
    let flags = a.flags.as_deref().map(item::parse_flags).transpose()?;
    s.with_db(&a.database_path, Access::Write, |s, db| {
        let (note, design) = open_item_target(s, db, &r, a.expected_revision.as_deref(), &a.database_path, "before document_set_item")?;
        write_item(&note, &a.name, &value, flags, a.confirm_security_change)?;
        save(&note)?;
        let warnings = match &design { Some(t) => raw_design_warnings(db, note.id(), t)?, None => vec![] };
        Ok(WriteResult {
            summary: note.summary(),
            items_written: vec![a.name.clone()],
            items_removed: vec![],
            items_not_found: vec![],
            compute_with_form: None,
            warnings,
            snapshot_id: design.and_then(|t| t.snapshot_id),
        })
    })
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RemoveItemArgs {
    pub database_path: String,
    pub note_id: Option<String>,
    pub unid: Option<String>,
    pub name: String,
    pub expected_revision: Option<String>,
    #[serde(default)]
    pub confirm_security_change: bool,
}

pub fn remove_item(s: &mut Session, a: RemoveItemArgs) -> Result<WriteResult> {
    let r = NoteRef::from_args(a.note_id.as_deref(), a.unid.as_deref())?;
    s.with_db(&a.database_path, Access::Write, |s, db| {
        let (note, design) = open_item_target(s, db, &r, a.expected_revision.as_deref(), &a.database_path, "before document_remove_item")?;
        if remove_item_checked(&note, &a.name, a.confirm_security_change)? == 0 {
            return Err(item_not_found(&a.name));
        }
        save(&note)?;
        let warnings = match &design { Some(t) => raw_design_warnings(db, note.id(), t)?, None => vec![] };
        Ok(WriteResult {
            summary: note.summary(),
            items_written: vec![],
            items_removed: vec![a.name.clone()],
            items_not_found: vec![],
            compute_with_form: None,
            warnings,
            snapshot_id: design.and_then(|t| t.snapshot_id),
        })
    })
}

// ---------------------------------------------------------------------------------------------
// Compute with form
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct ValidationError {
    pub phase: &'static str,
    pub field: Option<String>,
    pub native_status: u16,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct ComputeResult {
    pub valid: bool,
    pub errors: Vec<ValidationError>,
    /// Items added, changed or removed by the form's formulas.
    pub changed_items: Vec<String>,
}

fn phase_name(p: u16) -> &'static str {
    match p as u32 {
        domino_sys::CWF_DV_FORMULA => "default_value",
        domino_sys::CWF_IT_FORMULA => "input_translation",
        domino_sys::CWF_IV_FORMULA => "input_validation",
        domino_sys::CWF_COMPUTED_FORMULA => "computed",
        domino_sys::CWF_DATATYPE_CONVERSION => "datatype_conversion",
        domino_sys::CWF_COMPUTED_FORMULA_SAVE => "computed_on_save",
        _ => "unknown",
    }
}

/// Field name of the CDFIELD record passed to the compute-with-form callback. The variable
/// part follows the fixed record: default value, translation and validation formulas, then
/// the item name.
unsafe fn cd_field_name(pcd: *const c_void) -> Option<String> {
    if pcd.is_null() {
        return None;
    }
    // SAFETY: pcd points to a CDFIELD record in canonical format inside the form note.
    unsafe {
        let fixed = api().ODSLength(domino_sys::_CDFIELD as u16) as usize;
        let mut f = domino_sys::CDFIELD::default();
        let mut p = pcd;
        api().ODSReadMemory(&mut p as *mut _ as *mut _, domino_sys::_CDFIELD as u16, &mut f as *mut _ as *mut _, 1);
        let off = fixed + f.DVLength as usize + f.ITLength as usize + f.IVLength as usize;
        let name = std::slice::from_raw_parts((pcd as *const u8).add(off), f.NameLength as usize);
        Some(from_lmbcs(name))
    }
}

struct CwfContext {
    errors: Vec<ValidationError>,
}

unsafe extern "C" fn cwf_callback(
    pcd: *const c_void,
    phase: u16,
    error: domino_sys::STATUS,
    text: domino_sys::DHANDLE,
    text_size: u16,
    ctx: *mut c_void,
) -> u16 {
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // SAFETY: ctx is the CwfContext passed to NSFNoteComputeWithForm below.
        let ctx = unsafe { &mut *(ctx as *mut CwfContext) };
        let message = if text != 0 && text_size > 0 {
            // SAFETY: the error text block is valid for text_size bytes during the callback.
            unsafe {
                let p = api().OSLockObject(text) as *const u8;
                let s = from_lmbcs(std::slice::from_raw_parts(p, text_size as usize));
                api().OSUnlockObject(text);
                s.trim_end_matches('\0').to_string()
            }
        } else {
            crate::runtime::status_message(error).unwrap_or_else(|| format!("status {}", domino_sys::err(error)))
        };
        ctx.errors.push(ValidationError {
            phase: phase_name(phase),
            // SAFETY: see cd_field_name.
            field: unsafe { cd_field_name(pcd) },
            native_status: domino_sys::err(error),
            message,
        });
    }));
    let _ = r;
    domino_sys::CWF_NEXT_FIELD as u16
}

fn item_snapshot(note: &Note) -> BTreeMap<String, (u16, Vec<u8>)> {
    let mut m = BTreeMap::new();
    for i in note.items() {
        m.entry(i.name.to_lowercase()).or_insert_with(|| (i.data_type, i.raw()));
    }
    m
}

fn compute(note: &Note) -> Result<ComputeResult> {
    let before = item_snapshot(note);
    let mut ctx = CwfContext { errors: Vec::new() };
    // SAFETY: valid note handle; NULLHANDLE form means the note's own Form item is used; the
    // callback and its context live for the duration of the call.
    let st = unsafe {
        api().NSFNoteComputeWithForm(note.handle(), 0, 0, Some(cwf_callback), &mut ctx as *mut CwfContext as *mut c_void)
    };
    if st != 0 && ctx.errors.is_empty() {
        check(st, || "compute with form failed".into())?;
    }
    let after = item_snapshot(note);
    let mut changed: Vec<String> = after.iter().filter(|(k, v)| before.get(*k) != Some(*v)).map(|(k, _)| k.clone()).collect();
    changed.extend(before.keys().filter(|k| !after.contains_key(*k)).cloned());
    // Report original item-name casing where available.
    let names: HashMap<String, String> = note.items().into_iter().map(|i| (i.name.to_lowercase(), i.name)).collect();
    let changed = changed.into_iter().map(|k| names.get(&k).cloned().unwrap_or(k)).collect();
    Ok(ComputeResult { valid: ctx.errors.is_empty(), errors: ctx.errors, changed_items: changed })
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComputeArgs {
    pub database_path: String,
    pub note_id: Option<String>,
    pub unid: Option<String>,
    /// Save the document when validation succeeds (default false: dry run, nothing saved).
    #[serde(default)]
    pub save: bool,
    pub expected_revision: Option<String>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ComputeWithFormResult {
    #[serde(flatten)]
    pub result: ComputeResult,
    pub saved: bool,
    #[serde(flatten)]
    pub summary: NoteSummary,
}

pub fn compute_with_form(s: &mut Session, a: ComputeArgs) -> Result<ComputeWithFormResult> {
    let r = NoteRef::from_args(a.note_id.as_deref(), a.unid.as_deref())?;
    let access = if a.save { Access::Write } else { Access::Read };
    s.with_db(&a.database_path, access, |_, db| {
        let note = open_for_write(db, &r)?;
        check_revision(&note, a.expected_revision.as_deref())?;
        let result = compute(&note)?;
        let saved = a.save && result.valid;
        if saved {
            save(&note)?;
        }
        Ok(ComputeWithFormResult { result, saved, summary: note.summary() })
    })
}

// ---------------------------------------------------------------------------------------------
// Attachments
// ---------------------------------------------------------------------------------------------

fn attachments(note: &Note) -> Vec<(ItemRef, FileObjectInfo)> {
    note.items_named("$FILE").into_iter().filter_map(|i| item::file_object(&i).map(|f| (i, f))).collect()
}

fn find_attachment(note: &Note, file_name: &str) -> Result<(ItemRef, FileObjectInfo)> {
    let all = attachments(note);
    if let Some(a) = all.iter().find(|(_, f)| f.file_name == file_name) {
        return Ok(a.clone());
    }
    let ci: Vec<_> = all.iter().filter(|(_, f)| f.file_name.eq_ignore_ascii_case(file_name)).collect();
    match ci.as_slice() {
        [one] => Ok((*one).clone()),
        [] => Err(DominoError::new(
            ErrorCode::ItemNotFound,
            format!(
                "attachment '{file_name}' not found; attachments: [{}]",
                all.iter().map(|(_, f)| f.file_name.as_str()).collect::<Vec<_>>().join(", ")
            ),
        )),
        _ => Err(DominoError::invalid(format!("several attachments match '{file_name}' case-insensitively; use the exact name"))),
    }
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DocRefArgs {
    pub database_path: String,
    pub note_id: Option<String>,
    pub unid: Option<String>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct AttachmentList {
    #[serde(flatten)]
    pub summary: NoteSummary,
    pub attachments: Vec<FileObjectInfo>,
}

pub fn list_attachments(s: &mut Session, a: DocRefArgs) -> Result<AttachmentList> {
    let r = NoteRef::from_args(a.note_id.as_deref(), a.unid.as_deref())?;
    s.with_db(&a.database_path, Access::Read, |_, db| {
        let note = Note::open(db, &r, domino_sys::OPEN_RAW_MIME)?;
        Ok(AttachmentList { summary: note.summary(), attachments: attachments(&note).into_iter().map(|(_, f)| f).collect() })
    })
}

fn local_path(s: &Session, p: &str) -> Result<PathBuf> {
    let path = PathBuf::from(p);
    s.config.filesystem.check(&path)?;
    if path.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        return Err(DominoError::invalid(format!("'{p}' must not contain '..'")));
    }
    Ok(path)
}

fn path_lmbcs(p: &Path) -> Result<Vec<u8>> {
    let s = p.to_str().ok_or_else(|| DominoError::invalid("file path is not valid Unicode"))?;
    Ok(to_lmbcs_z(s))
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AddAttachmentArgs {
    pub database_path: String,
    pub note_id: Option<String>,
    pub unid: Option<String>,
    /// Absolute path of the local file to attach.
    pub file_path: String,
    /// Attachment name shown in Notes (default: the file name).
    pub attachment_name: Option<String>,
    /// Compress with LZ1 (default true).
    #[serde(default = "yes")]
    pub compress: bool,
    /// Replace an existing attachment with the same name.
    #[serde(default)]
    pub replace: bool,
    pub expected_revision: Option<String>,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct AttachmentWriteResult {
    #[serde(flatten)]
    pub summary: NoteSummary,
    pub attachment: Option<FileObjectInfo>,
    pub warnings: Vec<String>,
}

fn has_rich_text(note: &Note) -> bool {
    note.items().iter().any(|i| i.data_type as u32 == domino_sys::TYPE_COMPOSITE)
}

fn detach(note: &Note, item: &ItemRef) -> Result<()> {
    let file_name = item::file_object(item).map(|f| f.file_name);
    // SAFETY: valid note handle and item block from this note.
    check(unsafe { api().NSFNoteDetachFile(note.handle(), item.item_bid) }, || "cannot remove attachment object".into())?;
    // NSFNoteDetachFile deletes the file object; delete the $FILE item if it is still there.
    if let Some(left) = attachments(note).into_iter().find(|(_, f)| Some(&f.file_name) == file_name.as_ref())
    {
        // SAFETY: item block belongs to this note.
        check(unsafe { api().NSFItemDeleteByBLOCKID(note.handle(), left.0.item_bid) }, || "cannot delete $FILE item".into())?;
    }
    Ok(())
}

pub fn add_attachment(s: &mut Session, a: AddAttachmentArgs) -> Result<AttachmentWriteResult> {
    let r = NoteRef::from_args(a.note_id.as_deref(), a.unid.as_deref())?;
    let path = local_path(s, &a.file_path)?;
    let meta = std::fs::metadata(&path).map_err(|e| DominoError::invalid(format!("cannot read '{}': {e}", path.display())))?;
    if !meta.is_file() {
        return Err(DominoError::invalid(format!("'{}' is not a file", path.display())));
    }
    let name = match &a.attachment_name {
        Some(n) => n.clone(),
        None => path.file_name().and_then(|n| n.to_str()).map(str::to_string).ok_or_else(|| DominoError::invalid("file has no name"))?,
    };
    if name.is_empty() || name.contains(['/', '\\']) || name.chars().any(|c| c.is_control()) {
        return Err(DominoError::invalid(format!("invalid attachment name '{name}'")));
    }
    let native_path = path_lmbcs(&path)?;
    let native_name = to_lmbcs_z(&name);
    s.with_db(&a.database_path, Access::Write, |_, db| {
        let note = open_for_write(db, &r)?;
        check_revision(&note, a.expected_revision.as_deref())?;
        let mut warnings = Vec::new();
        if let Some((existing, _)) = attachments(&note).into_iter().find(|(_, f)| f.file_name.eq_ignore_ascii_case(&name)) {
            if !a.replace {
                return Err(DominoError::invalid(format!("an attachment named '{name}' already exists; pass replace: true")));
            }
            detach(&note, &existing)?;
            warnings.push(format!("replaced existing attachment '{name}'"));
        }
        let encoding = domino_sys::HOST_LOCAL | if a.compress { domino_sys::COMPRESS_LZ1 } else { domino_sys::COMPRESS_NONE };
        // SAFETY: valid note handle, NUL-terminated LMBCS strings.
        check(
            unsafe {
                api().NSFNoteAttachFile(
                    note.handle(),
                    c"$FILE".as_ptr(),
                    5,
                    native_path.as_ptr() as *const _,
                    native_name.as_ptr() as *const _,
                    encoding as u16,
                )
            },
            || format!("cannot attach '{}'", path.display()),
        )?;
        save(&note)?;
        let attachment = attachments(&note).into_iter().map(|(_, f)| f).find(|f| f.file_name.eq_ignore_ascii_case(&name));
        warnings.push(
            "the file is attached to the document, not embedded in a rich text item, so Notes lists it below the \
             document body"
                .into(),
        );
        Ok(AttachmentWriteResult { summary: note.summary(), attachment, warnings })
    })
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RemoveAttachmentArgs {
    pub database_path: String,
    pub note_id: Option<String>,
    pub unid: Option<String>,
    pub file_name: String,
    pub expected_revision: Option<String>,
}

pub fn remove_attachment(s: &mut Session, a: RemoveAttachmentArgs) -> Result<AttachmentWriteResult> {
    let r = NoteRef::from_args(a.note_id.as_deref(), a.unid.as_deref())?;
    s.with_db(&a.database_path, Access::Write, |_, db| {
        let note = open_for_write(db, &r)?;
        check_revision(&note, a.expected_revision.as_deref())?;
        let (item, info) = find_attachment(&note, &a.file_name)?;
        detach(&note, &item)?;
        save(&note)?;
        let mut warnings = Vec::new();
        if has_rich_text(&note) {
            warnings.push("rich text items may still show an icon that referred to the removed file".into());
        }
        Ok(AttachmentWriteResult { summary: note.summary(), attachment: Some(info), warnings })
    })
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExtractAttachmentArgs {
    pub database_path: String,
    pub note_id: Option<String>,
    pub unid: Option<String>,
    pub file_name: String,
    /// Absolute local path to write the file to.
    pub output_path: String,
    #[serde(default)]
    pub overwrite: bool,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ExtractResult {
    pub file_name: String,
    pub output_path: String,
    pub size: u64,
}

pub fn extract_attachment(s: &mut Session, a: ExtractAttachmentArgs) -> Result<ExtractResult> {
    let r = NoteRef::from_args(a.note_id.as_deref(), a.unid.as_deref())?;
    let out = local_path(s, &a.output_path)?;
    if out.exists() && !a.overwrite {
        return Err(DominoError::invalid(format!("'{}' already exists; pass overwrite: true", out.display())));
    }
    if !out.parent().is_some_and(|p| p.is_dir()) {
        return Err(DominoError::invalid(format!("the directory of '{}' does not exist", out.display())));
    }
    let native_out = path_lmbcs(&out)?;
    s.with_db(&a.database_path, Access::Read, |_, db| {
        let note = Note::open(db, &r, domino_sys::OPEN_RAW_MIME)?;
        let (item, info) = find_attachment(&note, &a.file_name)?;
        // SAFETY: valid note handle, item block and NUL-terminated output path.
        check(
            unsafe { api().NSFNoteExtractFile(note.handle(), item.item_bid, native_out.as_ptr() as *const _, std::ptr::null_mut()) },
            || format!("cannot extract '{}'", info.file_name),
        )?;
        let size = std::fs::metadata(&out).map(|m| m.len()).unwrap_or(info.size);
        Ok(ExtractResult { file_name: info.file_name, output_path: out.display().to_string(), size })
    })
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReadAttachmentArgs {
    pub database_path: String,
    pub note_id: Option<String>,
    pub unid: Option<String>,
    pub file_name: String,
    /// Maximum bytes to return (default and upper bound: `max_content_bytes`).
    pub max_bytes: Option<usize>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ReadAttachmentResult {
    pub file_name: String,
    pub size: u64,
    pub content_base64: String,
}

struct ExtractCtx {
    buf: Vec<u8>,
    limit: usize,
    overflow: bool,
}

unsafe extern "C" fn extract_callback(bytes: *const u8, len: u32, ctx: *mut c_void) -> domino_sys::STATUS {
    // SAFETY: ctx is the ExtractCtx passed below; bytes is valid for len bytes.
    let ctx = unsafe { &mut *(ctx as *mut ExtractCtx) };
    if ctx.buf.len() + len as usize > ctx.limit {
        ctx.overflow = true;
        return domino_sys::ERR_MEMORY as domino_sys::STATUS;
    }
    if len > 0 && !bytes.is_null() {
        ctx.buf.extend_from_slice(unsafe { std::slice::from_raw_parts(bytes, len as usize) });
    }
    0
}

pub fn read_attachment(s: &mut Session, a: ReadAttachmentArgs) -> Result<ReadAttachmentResult> {
    let r = NoteRef::from_args(a.note_id.as_deref(), a.unid.as_deref())?;
    let limit = a.max_bytes.unwrap_or(s.config.max_content_bytes).min(s.config.max_content_bytes);
    s.with_db(&a.database_path, Access::Read, |_, db| {
        let note = Note::open(db, &r, domino_sys::OPEN_RAW_MIME)?;
        let (item, info) = find_attachment(&note, &a.file_name)?;
        if info.size as usize > limit {
            return Err(DominoError::new(
                ErrorCode::ResponseTooLarge,
                format!("attachment is {} bytes, above the {limit}-byte limit; use document_extract_attachment", info.size),
            ));
        }
        let mut ctx = ExtractCtx { buf: Vec::with_capacity(info.size as usize), limit, overflow: false };
        // SAFETY: valid note handle and item; callback context lives for the call.
        let st = unsafe {
            api().NSFNoteExtractWithCallback(
                note.handle(),
                item.item_bid,
                std::ptr::null_mut(),
                0,
                Some(extract_callback),
                &mut ctx as *mut ExtractCtx as *mut c_void,
            )
        };
        if ctx.overflow {
            return Err(DominoError::new(ErrorCode::ResponseTooLarge, format!("attachment exceeds the {limit}-byte limit")));
        }
        check(st, || format!("cannot read '{}'", info.file_name))?;
        Ok(ReadAttachmentResult {
            file_name: info.file_name,
            size: ctx.buf.len() as u64,
            content_base64: base64::engine::general_purpose::STANDARD.encode(&ctx.buf),
        })
    })
}
