//! Design element enumeration, identification and metadata.

use serde::{Deserialize, Serialize};

use super::{DesignType, classify, split_title};
use crate::database::Database;
use crate::error::{DominoError, ErrorCode, Result};
use crate::lmbcs::{from_lmbcs, from_lmbcs_z};
use crate::note::{Note, NoteRef};
use crate::runtime::api;
use crate::time;
use crate::util::{note_id_hex, parse_note_id, parse_unid, unid_hex};

/// Note classes that hold user-visible design elements (excludes ACL, replication formulas
/// and the design collection).
pub const DESIGN_CLASSES: u16 = (domino_sys::NOTE_CLASS_FORM
    | domino_sys::NOTE_CLASS_VIEW
    | domino_sys::NOTE_CLASS_FILTER
    | domino_sys::NOTE_CLASS_FIELD
    | domino_sys::NOTE_CLASS_INFO
    | domino_sys::NOTE_CLASS_HELP
    | domino_sys::NOTE_CLASS_ICON) as u16;

// ods.h: SIG_ACTION_* = (n | WORDRECORDLENGTH); not emitted by bindgen.
const WORDRECORDLENGTH: u16 = 0xFF00;
const SIG_ACTION_FORMULA: u16 = 132 | WORDRECORDLENGTH;
const SIG_ACTION_LOTUSSCRIPT: u16 = 133 | WORDRECORDLENGTH;
const SIG_ACTION_FORMULAONLY: u16 = 146 | WORDRECORDLENGTH;
const SIG_ACTION_JAVAAGENT: u16 = 147 | WORDRECORDLENGTH;
const SIG_ACTION_JAVA: u16 = 148 | WORDRECORDLENGTH;

/// Identifies one design element: by UNID, by NoteID, or by name/alias (optionally narrowed by
/// design type). Exactly one of `unid`, `note_id`, `name` must be given.
#[derive(Debug, Clone, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DesignSelector {
    /// Design type, e.g. `form`, `view`, `agent`, `script_library`, `xpage`, `stylesheet`.
    /// Required when identifying by name if names may collide across types.
    pub design_type: Option<DesignType>,
    /// Design element name or alias (case-insensitive). For resources and XPages this is the
    /// file name, e.g. `app.css` or `home.xsp`.
    pub name: Option<String>,
    /// Universal ID (32 hex digits).
    pub unid: Option<String>,
    /// NoteID in hex (database-specific).
    pub note_id: Option<String>,
}

impl DesignSelector {
    pub fn describe(&self) -> String {
        if let Some(u) = &self.unid {
            return format!("design element UNID {u}");
        }
        if let Some(id) = &self.note_id {
            return format!("design element note ID {id}");
        }
        match (&self.design_type, &self.name) {
            (Some(t), Some(n)) => format!("{t} '{n}'"),
            (None, Some(n)) => format!("design element '{n}'"),
            _ => "design element".into(),
        }
    }
}

/// Summary of a design element.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct DesignEntry {
    pub name: String,
    pub aliases: Vec<String>,
    pub design_type: DesignType,
    pub note_id: String,
    pub unid: String,
    pub note_class: u16,
    /// `$Flags` design flags.
    pub flags: String,
    /// `$FlagsExt` extended design flags.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub flags_ext: String,
    pub modified: Option<String>,
    /// Native revision token (originator sequence and sequence time).
    pub revision: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    /// Source language for code elements (lotusscript, formula, java, javascript,
    /// server_javascript, xsp, simple_action).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// Template this element inherits from (`$Class`), when set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inherits_from: Option<String>,
    /// "Prohibit design refresh or replace to modify" (`P` flag).
    pub prohibit_design_refresh: bool,
    pub hidden_from_notes: bool,
    pub hidden_from_web: bool,
    pub is_private: bool,
}

pub fn language_of(t: DesignType, note: &Note) -> Option<String> {
    let assist = note.get("$AssistType").and_then(|v| v.as_list().first().and_then(|s| s.parse::<f64>().ok()));
    language_for(t, assist)
}

/// The source language of a design type; agents need their `$AssistType`.
fn language_for(t: DesignType, assist_type: Option<f64>) -> Option<String> {
    let s = match t {
        DesignType::Agent => match assist_type.map(|v| v as i64 as u16) {
            Some(SIG_ACTION_LOTUSSCRIPT) => "lotusscript",
            Some(SIG_ACTION_FORMULA) | Some(SIG_ACTION_FORMULAONLY) | Some(0) | Some(1) | Some(2) => "formula",
            Some(SIG_ACTION_JAVA) | Some(SIG_ACTION_JAVAAGENT) => "java",
            Some(_) => "simple_action",
            None => return None,
        },
        DesignType::ScriptLibrary | DesignType::DatabaseScript => "lotusscript",
        DesignType::JavascriptLibrary => "javascript",
        DesignType::ServerJavascriptLibrary => "server_javascript",
        DesignType::JavaLibrary => "java",
        DesignType::Xpage | DesignType::CustomControl => "xsp",
        DesignType::Stylesheet => "css",
        _ => return None,
    };
    Some(s.to_string())
}

/// What a [`DesignEntry`] is built from: an open note, or a search match and its summary.
struct EntrySource {
    title: Option<String>,
    flags: Option<String>,
    flags_ext: Option<String>,
    comment: Option<String>,
    class_item: Option<String>,
    assist_type: Option<f64>,
    class: u16,
    note_id: u32,
    unid: domino_sys::UNID,
    modified: domino_sys::TIMEDATE,
    oid: domino_sys::ORIGINATORID,
}

fn build_entry(src: EntrySource) -> DesignEntry {
    let title = src.title.unwrap_or_default();
    let flags = src.flags.unwrap_or_default();
    let design_type = classify(src.class, &flags);
    let (mut name, mut aliases) = split_title(&title);
    if design_type == DesignType::DatabaseIcon {
        // The icon note's $TITLE holds the database title and template information.
        name.clear();
    }
    if name.is_empty() {
        // Single-instance notes (icon, about, using) carry no title.
        name = match design_type {
            DesignType::AboutDocument => "About Database".into(),
            DesignType::UsingDocument => "Using Database".into(),
            DesignType::DatabaseIcon => "Icon".into(),
            _ => String::new(),
        };
        aliases.clear();
    }
    let non_empty = |s: Option<String>| s.filter(|v| !v.trim().is_empty());
    DesignEntry {
        name,
        aliases,
        design_type,
        note_id: note_id_hex(src.note_id),
        unid: unid_hex(&src.unid),
        note_class: src.class,
        flags_ext: src.flags_ext.unwrap_or_default(),
        modified: time::to_iso(&src.modified),
        revision: format!("{}-{:08X}{:08X}", src.oid.Sequence, src.oid.SequenceTime.Innards[1], src.oid.SequenceTime.Innards[0]),
        comment: non_empty(src.comment),
        language: language_for(design_type, src.assist_type),
        inherits_from: non_empty(src.class_item),
        prohibit_design_refresh: flags.contains('P'),
        hidden_from_notes: flags.contains('n') || flags.contains('0'),
        hidden_from_web: flags.contains('w'),
        is_private: flags.contains('V'),
        flags,
    }
}

/// Builds the summary of an open design note.
pub fn entry(note: &Note) -> DesignEntry {
    build_entry(EntrySource {
        title: note.get_text("$TITLE", "|"),
        flags: note.get_text("$Flags", ""),
        flags_ext: note.get_text("$FlagsExt", ""),
        comment: note.get_text("$Comment", "\n"),
        class_item: note.get_text("$Class", ", "),
        assist_type: note.get("$AssistType").and_then(|v| v.as_list().first().and_then(|s| s.parse::<f64>().ok())),
        class: note.class(),
        note_id: note.id(),
        unid: note.unid(),
        modified: note.modified(),
        oid: note.oid(),
    })
}

/// The summary items of a search match: an ITEM_TABLE, one ITEM (name and value length) per
/// item, then each item's name and value; a value starts with its data type WORD.
struct Summary {
    items: Vec<(String, u16, Vec<u8>)>,
}

impl Summary {
    fn parse(buf: &[u8]) -> Summary {
        let word = |at: usize| buf.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
        let mut items = Vec::new();
        let Some(count) = word(2) else { return Summary { items } };
        let mut heads = Vec::new();
        for i in 0..count as usize {
            match (word(4 + i * 4), word(6 + i * 4)) {
                (Some(n), Some(v)) => heads.push((n as usize, v as usize)),
                _ => return Summary { items },
            }
        }
        let mut at = 4 + count as usize * 4;
        for (nlen, vlen) in heads {
            let (Some(name), Some(value)) = (buf.get(at..at + nlen), buf.get(at + nlen..at + nlen + vlen)) else { break };
            at += nlen + vlen;
            if value.len() >= 2 {
                items.push((from_lmbcs(name).to_ascii_lowercase(), u16::from_le_bytes([value[0], value[1]]), value[2..].to_vec()));
            }
        }
        Summary { items }
    }

    fn value(&self, name: &str) -> Option<(u16, &[u8])> {
        let n = name.to_ascii_lowercase();
        self.items.iter().find(|(k, ..)| *k == n).map(|(_, t, v)| (*t, v.as_slice()))
    }

    fn text(&self, name: &str, sep: &str) -> Option<String> {
        let (t, v) = self.value(name)?;
        match t as u32 {
            domino_sys::TYPE_TEXT => Some(from_lmbcs(v)),
            domino_sys::TYPE_TEXT_LIST => {
                let n = u16::from_le_bytes([*v.first()?, *v.get(1)?]) as usize;
                let mut at = 2 + n * 2;
                let mut parts = Vec::with_capacity(n);
                for i in 0..n {
                    let len = u16::from_le_bytes([*v.get(2 + i * 2)?, *v.get(3 + i * 2)?]) as usize;
                    parts.push(from_lmbcs(v.get(at..at + len)?));
                    at += len;
                }
                Some(parts.join(sep))
            }
            _ => None,
        }
    }

    fn number(&self, name: &str) -> Option<f64> {
        let (t, v) = self.value(name)?;
        let f = |b: &[u8]| b.get(..8).map(|x| f64::from_le_bytes(x.try_into().unwrap_or([0; 8])));
        match t as u32 {
            domino_sys::TYPE_NUMBER => f(v),
            // RANGE header (ListEntries, RangeEntries), then the numbers.
            domino_sys::TYPE_NUMBER_RANGE => f(v.get(4..)?),
            domino_sys::TYPE_TEXT | domino_sys::TYPE_TEXT_LIST => self.text(name, ",").and_then(|s| s.split(',').next().and_then(|x| x.trim().parse().ok())),
            _ => None,
        }
    }
}

struct EnumCtx {
    out: Vec<DesignEntry>,
}

unsafe extern "C" fn enum_cb(ctx: *mut std::ffi::c_void, m: *mut domino_sys::SEARCH_MATCH, summary: *mut domino_sys::ITEM_TABLE) -> u16 {
    // SAFETY: ctx is the EnumCtx passed to NSFSearch; the match may be unaligned; the summary
    // buffer holds SummaryLength bytes.
    let ctx = unsafe { &mut *(ctx as *mut EnumCtx) };
    let sm = unsafe { std::ptr::read_unaligned(m) };
    if sm.SERetFlags as u32 & domino_sys::SE_FMATCH == 0 {
        return 0;
    }
    let buf = if summary.is_null() { &[][..] } else { unsafe { std::slice::from_raw_parts(summary as *const u8, sm.SummaryLength as usize) } };
    let s = Summary::parse(buf);
    ctx.out.push(build_entry(EntrySource {
        title: s.text("$TITLE", "|"),
        flags: s.text("$Flags", ""),
        flags_ext: s.text("$FlagsExt", ""),
        comment: s.text("$Comment", "\n"),
        class_item: s.text("$Class", ", "),
        assist_type: s.number("$AssistType"),
        class: sm.NoteClass,
        note_id: sm.ID.NoteID,
        unid: domino_sys::UNID { File: sm.OriginatorID.File, Note: sm.OriginatorID.Note },
        modified: sm.ID.Note,
        oid: sm.OriginatorID,
    }));
    0
}

/// Design notes of the classes in `class` with their summaries, in one search (a single
/// streamed request for remote databases, instead of opening each note).
fn search_entries(db: &Database, class: u16) -> Result<Vec<DesignEntry>> {
    let mut ctx = EnumCtx { out: Vec::new() };
    let mut until = domino_sys::TIMEDATE::default();
    // SAFETY: valid db handle; no formula selects every note of the class; the callback only
    // touches ctx during the call.
    let st = unsafe {
        api().NSFSearch(db.handle(), 0, std::ptr::null_mut(), domino_sys::SEARCH_SUMMARY as u16, class, std::ptr::null_mut(), Some(enum_cb), &mut ctx as *mut EnumCtx as *mut std::ffi::c_void, &mut until)
    };
    if st != 0 {
        return Err(DominoError::native(st, "cannot enumerate design elements"));
    }
    // Search matches do not carry NOTE_CLASS_DEFAULT; mark the default note of each class (the
    // default form and view, the icon, About and Using documents) as an open note reports it.
    let mut defaults = Vec::new();
    for c in [domino_sys::NOTE_CLASS_FORM, domino_sys::NOTE_CLASS_VIEW, domino_sys::NOTE_CLASS_FILTER, domino_sys::NOTE_CLASS_FIELD, domino_sys::NOTE_CLASS_INFO, domino_sys::NOTE_CLASS_HELP, domino_sys::NOTE_CLASS_ICON] {
        if class as u32 & c == 0 {
            continue;
        }
        let mut id: u32 = 0;
        // SAFETY: valid db handle and output pointer.
        if unsafe { api().NSFDbGetSpecialNoteID(db.handle(), (domino_sys::SPECIAL_ID_NOTE | c) as u16, &mut id) } == 0 && id != 0 {
            defaults.push(id);
        }
    }
    let default_bit = domino_sys::NOTE_CLASS_DEFAULT as u16;
    for e in &mut ctx.out {
        if parse_note_id(&e.note_id).is_some_and(|id| defaults.contains(&id)) {
            e.note_class |= default_bit;
        }
    }
    Ok(ctx.out)
}

pub fn class_mask(types: &[DesignType]) -> u16 {
    if types.is_empty() || types.contains(&DesignType::Other) {
        return DESIGN_CLASSES;
    }
    types.iter().fold(0u16, |m, t| m | t.note_class())
}

/// Lists design elements, optionally restricted to the given types.
pub fn enumerate(db: &Database, types: &[DesignType]) -> Result<Vec<DesignEntry>> {
    let mut out = search_entries(db, class_mask(types))?;
    out.retain(|e| types.is_empty() || types.contains(&e.design_type));
    out.sort_by(|a, b| (a.design_type.as_str(), a.name.to_lowercase()).cmp(&(b.design_type.as_str(), b.name.to_lowercase())));
    Ok(out)
}

pub(crate) fn is_design_class(class: u16) -> bool {
    class as u32 & domino_sys::NOTE_CLASS_DOCUMENT == 0 && class as u32 & !domino_sys::NOTE_CLASS_DEFAULT != 0
}

fn not_design(what: &str) -> DominoError {
    DominoError::new(ErrorCode::DesignNotFound, format!("{what} is not a design element"))
}

fn names_match(e: &DesignEntry, wanted: &str) -> bool {
    let w = wanted.trim();
    e.name.eq_ignore_ascii_case(w) || e.aliases.iter().any(|a| a.eq_ignore_ascii_case(w))
}

/// Resolves a selector to exactly one design element. Ambiguous names are an error listing
/// the candidates; nothing is ever picked arbitrarily.
pub fn resolve(db: &Database, sel: &DesignSelector) -> Result<DesignEntry> {
    let given = [sel.unid.is_some(), sel.note_id.is_some(), sel.name.is_some()].iter().filter(|b| **b).count();
    if given != 1 {
        return Err(DominoError::invalid("identify the design element with exactly one of unid, note_id or name (plus optional design_type)"));
    }
    let check_type = |e: DesignEntry| -> Result<DesignEntry> {
        match sel.design_type {
            Some(t) if t != e.design_type => Err(DominoError::new(
                ErrorCode::DesignNotFound,
                format!("{} is a {}, not a {t}", sel.describe(), e.design_type),
            )),
            _ => Ok(e),
        }
    };
    if let Some(u) = &sel.unid {
        let unid = parse_unid(u).ok_or_else(|| DominoError::invalid(format!("invalid unid '{u}': expected 32 hex digits")))?;
        let note = Note::open(db, &NoteRef::Unid(unid), domino_sys::OPEN_SUMMARY).map_err(|e| design_not_found(e, sel))?;
        if !is_design_class(note.class()) {
            return Err(not_design(&sel.describe()));
        }
        return check_type(entry(&note));
    }
    if let Some(id) = &sel.note_id {
        let nid = parse_note_id(id).ok_or_else(|| DominoError::invalid(format!("invalid note_id '{id}': expected hex such as 000012FA")))?;
        let note = Note::open(db, &NoteRef::Id(nid), domino_sys::OPEN_SUMMARY).map_err(|e| design_not_found(e, sel))?;
        if !is_design_class(note.class()) {
            return Err(not_design(&sel.describe()));
        }
        return check_type(entry(&note));
    }
    let name = sel.name.as_deref().unwrap_or_default();
    if name.trim().is_empty() {
        return Err(DominoError::invalid("design element name is empty"));
    }
    let types: Vec<DesignType> = sel.design_type.into_iter().collect();
    let mut matches: Vec<DesignEntry> = enumerate(db, &types)?.into_iter().filter(|e| names_match(e, name)).collect();
    match matches.len() {
        0 => Err(DominoError::new(ErrorCode::DesignNotFound, format!("{} not found", sel.describe()))),
        1 => Ok(matches.remove(0)),
        _ => Err(DominoError::new(
            ErrorCode::AmbiguousDesignName,
            format!("{} matches {} design elements; identify it by design_type, unid or note_id", sel.describe(), matches.len()),
        )
        .with_details(serde_json::json!({
            "candidates": matches.iter().map(|m| serde_json::json!({
                "name": m.name, "aliases": m.aliases, "design_type": m.design_type, "note_id": m.note_id, "unid": m.unid
            })).collect::<Vec<_>>()
        }))),
    }
}

fn design_not_found(e: DominoError, sel: &DesignSelector) -> DominoError {
    if e.code == ErrorCode::DocumentNotFound {
        DominoError { code: ErrorCode::DesignNotFound, message: format!("{} not found", sel.describe()), ..e }
    } else {
        e
    }
}

/// Signature state of a note.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct SignatureInfo {
    pub signed: bool,
    /// True when the signature verified against the note's current content.
    pub valid: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub certifier: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signed_at: Option<String>,
    /// Native verification message when the signature is present but did not verify.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

/// Verifies the note's signature (`NSFNoteVerifySignature`). The note must be opened fully.
pub fn signature(note: &Note) -> SignatureInfo {
    if !note.has_item("$Signature") {
        return SignatureInfo { signed: false, valid: false, signer: None, certifier: None, signed_at: None, problem: None };
    }
    let mut when = domino_sys::TIMEDATE::default();
    let mut signer = [0u8; domino_sys::MAXUSERNAME as usize + 1];
    let mut certifier = [0u8; domino_sys::MAXUSERNAME as usize + 1];
    // SAFETY: valid note handle; output buffers of MAXUSERNAME+1 as documented.
    let st = unsafe {
        api().NSFNoteVerifySignature(note.handle(), std::ptr::null_mut(), &mut when, signer.as_mut_ptr() as *mut _, certifier.as_mut_ptr() as *mut _)
    };
    let name = |b: &[u8]| Some(from_lmbcs_z(b)).filter(|s| !s.is_empty());
    if st == 0 {
        SignatureInfo { signed: true, valid: true, signer: name(&signer), certifier: name(&certifier), signed_at: time::to_iso(&when), problem: None }
    } else {
        SignatureInfo {
            signed: true,
            valid: false,
            signer: name(&signer),
            certifier: name(&certifier),
            signed_at: time::to_iso(&when),
            problem: Some(DominoError::native(st, "signature verification failed").message),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mask() {
        assert_eq!(class_mask(&[]), DESIGN_CLASSES);
        assert_eq!(class_mask(&[DesignType::Form, DesignType::View]), (domino_sys::NOTE_CLASS_FORM | domino_sys::NOTE_CLASS_VIEW) as u16);
        assert!(is_design_class(domino_sys::NOTE_CLASS_FORM as u16));
        assert!(is_design_class((domino_sys::NOTE_CLASS_VIEW | domino_sys::NOTE_CLASS_DEFAULT) as u16));
        assert!(!is_design_class(domino_sys::NOTE_CLASS_DOCUMENT as u16));
    }
}

/// Warning for a write that broke or removed a signature: `before` is the element's signature
/// before the write, `after` the stored element's afterwards.
pub fn signature_warning(name: &str, before: &SignatureInfo, after: &SignatureInfo) -> Option<String> {
    if after.signed && !after.valid {
        return Some(format!("the signature of '{name}' no longer verifies; sign it again with design_sign before it runs with signer rights"));
    }
    if before.signed && !after.signed {
        let by = before.signer.as_deref().map(|s| format!(" by {s}")).unwrap_or_default();
        return Some(format!("'{name}' was signed{by}; the native DXL importer stored it unsigned (sign it with design_sign before it runs with signer rights)"));
    }
    None
}
