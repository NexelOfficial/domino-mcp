//! Design element enumeration, identification and metadata.

use serde::{Deserialize, Serialize};

use super::{DesignType, classify, split_title};
use crate::database::Database;
use crate::error::{DominoError, ErrorCode, Result};
use crate::lmbcs::from_lmbcs_z;
use crate::note::{Note, NoteRef};
use crate::ops::search::note_ids_by_class;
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
    let s = match t {
        DesignType::Agent => {
            let at = note.get("$AssistType").and_then(|v| v.as_list().first().and_then(|s| s.parse::<f64>().ok()));
            match at.map(|v| v as i64 as u16) {
                Some(SIG_ACTION_LOTUSSCRIPT) => "lotusscript",
                Some(SIG_ACTION_FORMULA) | Some(SIG_ACTION_FORMULAONLY) | Some(0) | Some(1) | Some(2) => "formula",
                Some(SIG_ACTION_JAVA) | Some(SIG_ACTION_JAVAAGENT) => "java",
                Some(_) => "simple_action",
                None => return None,
            }
        }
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

/// Builds the summary of an open design note.
pub fn entry(note: &Note) -> DesignEntry {
    let title = note.get_text("$TITLE", "|").unwrap_or_default();
    let flags = note.get_text("$Flags", "").unwrap_or_default();
    let class = note.class();
    let design_type = classify(class, &flags);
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
        note_id: note_id_hex(note.id()),
        unid: unid_hex(&note.unid()),
        note_class: class,
        flags_ext: note.get_text("$FlagsExt", "").unwrap_or_default(),
        modified: time::to_iso(&note.modified()),
        revision: note.revision(),
        comment: non_empty(note.get_text("$Comment", "\n")),
        language: language_of(design_type, note),
        inherits_from: non_empty(note.get_text("$Class", ", ")),
        prohibit_design_refresh: flags.contains('P'),
        hidden_from_notes: flags.contains('n') || flags.contains('0'),
        hidden_from_web: flags.contains('w'),
        is_private: flags.contains('V'),
        flags,
    }
}

/// Note class mask for a set of design types (all design classes when empty).
pub fn class_mask(types: &[DesignType]) -> u16 {
    if types.is_empty() || types.contains(&DesignType::Other) {
        return DESIGN_CLASSES;
    }
    types.iter().fold(0u16, |m, t| m | t.note_class())
}

/// Lists design elements, optionally restricted to the given types.
pub fn enumerate(db: &Database, types: &[DesignType]) -> Result<Vec<DesignEntry>> {
    let mut out = Vec::new();
    for id in note_ids_by_class(db, class_mask(types))? {
        let Ok(note) = Note::open(db, &NoteRef::Id(id), domino_sys::OPEN_SUMMARY) else { continue };
        let e = entry(&note);
        if types.is_empty() || types.contains(&e.design_type) {
            out.push(e);
        }
    }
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
