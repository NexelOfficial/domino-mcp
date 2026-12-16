//! Native note handles (documents and design notes).

use domino_sys::{BLOCKID, DHANDLE, ORIGINATORID, TIMEDATE, UNID};

use crate::database::Database;
use crate::error::{DominoError, ErrorCode, Result, check};
use crate::item::{self, ItemRef, ItemValue};
use crate::lmbcs::to_lmbcs;
use crate::runtime::api;
use crate::time;
use crate::util::{note_id_hex, parse_note_id, parse_unid, unid_hex};

/// An open note (`NSFNoteOpenExt` / `NSFNoteCreate` / `NSFNoteClose`). `!Send`.
pub struct Note {
    handle: DHANDLE,
    _not_send: std::marker::PhantomData<*const ()>,
}

/// Identifies a note either by NoteID or UNID.
#[derive(Debug, Clone)]
pub enum NoteRef {
    Id(u32),
    Unid(UNID),
}

impl NoteRef {
    /// Builds a reference from optional `note_id` / `unid` strings, requiring exactly one.
    pub fn from_args(note_id: Option<&str>, unid: Option<&str>) -> Result<Self> {
        match (note_id, unid) {
            (Some(_), Some(_)) => Err(DominoError::invalid("provide either note_id or unid, not both")),
            (None, None) => Err(DominoError::invalid("provide note_id or unid")),
            (Some(id), None) => parse_note_id(id)
                .map(NoteRef::Id)
                .ok_or_else(|| DominoError::invalid(format!("invalid note_id '{id}': expected hex such as 000012FA"))),
            (None, Some(u)) => parse_unid(u)
                .map(NoteRef::Unid)
                .ok_or_else(|| DominoError::invalid(format!("invalid unid '{u}': expected 32 hex digits"))),
        }
    }

    pub fn describe(&self) -> String {
        match self {
            NoteRef::Id(id) => format!("note ID {}", note_id_hex(*id)),
            NoteRef::Unid(u) => format!("UNID {}", unid_hex(u)),
        }
    }
}

fn not_found(e: DominoError, what: &str) -> DominoError {
    let code = e.native_code().map(|c| c as u32);
    if matches!(code, Some(domino_sys::ERR_NOT_FOUND) | Some(domino_sys::ERR_NOTE_DELETED) | Some(domino_sys::ERR_INVALID_NOTE)) {
        DominoError { code: ErrorCode::DocumentNotFound, message: format!("{what} not found"), ..e }
    } else {
        e
    }
}

impl Note {
    pub fn open(db: &Database, r: &NoteRef, flags: u32) -> Result<Note> {
        let mut h: DHANDLE = 0;
        match r {
            NoteRef::Id(id) => {
                // SAFETY: valid db handle and output pointer.
                let st = unsafe { api().NSFNoteOpenExt(db.handle(), *id, flags, &mut h) };
                check(st, || format!("cannot open {}", r.describe())).map_err(|e| not_found(e, &r.describe()))?;
            }
            NoteRef::Unid(u) => {
                let mut unid = *u;
                // SAFETY: valid db handle, UNID and output pointer.
                let st = unsafe { api().NSFNoteOpenByUNIDExtended(db.handle(), &mut unid, flags, &mut h) };
                check(st, || format!("cannot open {}", r.describe())).map_err(|e| not_found(e, &r.describe()))?;
            }
        }
        Ok(Note { handle: h, _not_send: std::marker::PhantomData })
    }

    pub fn create(db: &Database) -> Result<Note> {
        let mut h: DHANDLE = 0;
        // SAFETY: valid db handle and output pointer.
        check(unsafe { api().NSFNoteCreate(db.handle(), &mut h) }, || "NSFNoteCreate".into())?;
        Ok(Note { handle: h, _not_send: std::marker::PhantomData })
    }

    /// Duplicates a note in memory (`NSFNoteCopy`); the copy has no NoteID until updated.
    pub fn copy(&self) -> Result<Note> {
        let mut h: DHANDLE = 0;
        // SAFETY: valid note handle.
        check(unsafe { api().NSFNoteCopy(self.handle, &mut h) }, || "NSFNoteCopy".into())?;
        Ok(Note { handle: h, _not_send: std::marker::PhantomData })
    }

    pub fn handle(&self) -> DHANDLE {
        self.handle
    }

    fn info<T: Default>(&self, what: u32) -> T {
        let mut v = T::default();
        // SAFETY: the output type matches the documented type for each _NOTE_* selector used here.
        unsafe { api().NSFNoteGetInfo(self.handle, what as u16, &mut v as *mut T as *mut _) };
        v
    }

    /// Sets the in-memory NoteID (0 makes the next update store a new note).
    pub fn set_note_id(&self, id: u32) {
        let mut v = id;
        // SAFETY: _NOTE_ID takes a NOTEID.
        unsafe { api().NSFNoteSetInfo(self.handle, domino_sys::_NOTE_ID as u16, &mut v as *mut u32 as *mut _) };
    }

    /// Sets the in-memory note class (NOTE_CLASS_*).
    pub fn set_class(&self, class: u16) {
        let mut v = class;
        // SAFETY: _NOTE_CLASS takes a WORD.
        unsafe { api().NSFNoteSetInfo(self.handle, domino_sys::_NOTE_CLASS as u16, &mut v as *mut u16 as *mut _) };
    }

    /// Sets the in-memory originator ID (UNID plus sequence information).
    pub fn set_oid(&self, oid: ORIGINATORID) {
        let mut v = oid;
        // SAFETY: _NOTE_OID takes an ORIGINATORID.
        unsafe { api().NSFNoteSetInfo(self.handle, domino_sys::_NOTE_OID as u16, &mut v as *mut ORIGINATORID as *mut _) };
    }

    /// Copies an item (from any open note) into this note (`NSFItemCopy`).
    /// Signs the note in memory with the current Notes ID (`NSFNoteSign`): every item flagged
    /// ITEM_SIGN is covered. The caller saves the note.
    pub fn sign(&self) -> Result<()> {
        // SAFETY: valid note handle.
        check(unsafe { api().NSFNoteSign(self.handle()) }, || "cannot sign the note".into())
    }

    /// Signs active rich-text content (hotspots, buttons) with the current ID; returns whether
    /// anything was signed.
    pub fn sign_hotspots(&self) -> Result<bool> {
        let mut signed: domino_sys::BOOL = 0;
        // SAFETY: valid note handle and BOOL output.
        check(unsafe { api().NSFNoteSignHotspots(self.handle(), 0, &mut signed) }, || "cannot sign the note's hotspots".into())?;
        Ok(signed != 0)
    }

    pub fn copy_item_from(&self, item: &ItemRef) -> Result<()> {
        // SAFETY: valid note handle; the item block belongs to a note that is still open.
        check(unsafe { api().NSFItemCopy(self.handle, item.item_bid) }, || format!("cannot copy item '{}'", item.name))
    }

    pub fn id(&self) -> u32 {
        self.info::<u32>(domino_sys::_NOTE_ID)
    }

    pub fn oid(&self) -> ORIGINATORID {
        self.info::<ORIGINATORID>(domino_sys::_NOTE_OID)
    }

    pub fn unid(&self) -> UNID {
        let oid = self.oid();
        UNID { File: oid.File, Note: oid.Note }
    }

    pub fn class(&self) -> u16 {
        self.info::<u16>(domino_sys::_NOTE_CLASS)
    }

    pub fn modified(&self) -> TIMEDATE {
        self.info::<TIMEDATE>(domino_sys::_NOTE_MODIFIED)
    }

    pub fn added_to_file(&self) -> TIMEDATE {
        self.info::<TIMEDATE>(domino_sys::_NOTE_ADDED_TO_FILE)
    }

    pub fn note_flags(&self) -> u16 {
        self.info::<u16>(domino_sys::_NOTE_FLAGS)
    }

    pub fn parent_note_id(&self) -> u32 {
        self.info::<u32>(domino_sys::_NOTE_PARENT_NOTEID)
    }

    /// Native revision: originator sequence number and sequence time, which the database
    /// advances on every saved change.
    pub fn revision(&self) -> String {
        let oid = self.oid();
        format!("{}-{:08X}{:08X}", oid.Sequence, oid.SequenceTime.Innards[1], oid.SequenceTime.Innards[0])
    }

    pub fn summary(&self) -> NoteSummary {
        NoteSummary {
            note_id: note_id_hex(self.id()),
            unid: unid_hex(&self.unid()),
            note_class: self.class(),
            modified: time::to_iso(&self.modified()),
            created: time::to_iso(&self.oid().Note),
            revision: self.revision(),
        }
    }

    /// Saves the note (`NSFNoteUpdateExtended`).
    pub fn update(&self, flags: u32) -> Result<()> {
        // SAFETY: valid note handle.
        check(unsafe { api().NSFNoteUpdateExtended(self.handle, flags) }, || "NSFNoteUpdateExtended failed".into())
    }

    /// All items in storage order (duplicates included).
    pub fn items(&self) -> Vec<ItemRef> {
        let mut out = Vec::new();
        let mut item = BLOCKID::default();
        let mut dtype = 0u16;
        let mut value = BLOCKID::default();
        let mut len = 0u32;
        // SAFETY: NULL name with length 0 enumerates items from the first one.
        let mut st = unsafe { api().NSFItemInfo(self.handle, std::ptr::null(), 0, &mut item, &mut dtype, &mut value, &mut len) };
        while st == 0 {
            out.push(item::query(self.handle, item));
            let prev = item;
            // SAFETY: continue from the previous item block.
            st = unsafe { api().NSFItemInfoNext(self.handle, prev, std::ptr::null(), 0, &mut item, &mut dtype, &mut value, &mut len) };
        }
        out
    }

    /// All items with the given name (case-insensitive, as Notes compares item names).
    pub fn items_named(&self, name: &str) -> Vec<ItemRef> {
        let n = to_lmbcs(name);
        let mut out = Vec::new();
        let mut item = BLOCKID::default();
        let mut dtype = 0u16;
        let mut value = BLOCKID::default();
        let mut len = 0u32;
        // SAFETY: name buffer and length match.
        let mut st = unsafe {
            api().NSFItemInfo(self.handle, n.as_ptr() as *const _, n.len() as u16, &mut item, &mut dtype, &mut value, &mut len)
        };
        while st == 0 {
            out.push(item::query(self.handle, item));
            let prev = item;
            // SAFETY: continue the named enumeration.
            st = unsafe {
                api().NSFItemInfoNext(self.handle, prev, n.as_ptr() as *const _, n.len() as u16, &mut item, &mut dtype, &mut value, &mut len)
            };
        }
        out
    }

    pub fn has_item(&self, name: &str) -> bool {
        !self.items_named(name).is_empty()
    }

    /// Decoded value of the first item with this name.
    pub fn get(&self, name: &str) -> Option<ItemValue> {
        self.items_named(name).first().map(|i| i.decode(self.handle))
    }

    /// Text of the first item with this name (text lists joined by `sep`).
    pub fn get_text(&self, name: &str, sep: &str) -> Option<String> {
        self.get(name).and_then(|v| v.as_text(sep))
    }

    /// Deletes every item with this name; returns how many were removed.
    pub fn delete_items(&self, name: &str) -> Result<usize> {
        let n = to_lmbcs(name);
        let mut count = 0;
        loop {
            // SAFETY: name buffer and length match.
            let st = unsafe { api().NSFItemDelete(self.handle, n.as_ptr() as *const _, n.len() as u16) };
            if st == 0 {
                count += 1;
                continue;
            }
            if domino_sys::err(st) as u32 == domino_sys::ERR_ITEM_NOT_FOUND {
                return Ok(count);
            }
            return check(st, || format!("cannot delete item '{name}'")).map(|_| count);
        }
    }

    /// Appends an item with raw value bytes (without the leading type WORD).
    pub fn append_raw(&self, name: &str, flags: u16, data_type: u16, value: &[u8]) -> Result<()> {
        let n = to_lmbcs(name);
        if n.len() > u16::MAX as usize {
            return Err(DominoError::invalid("item name too long"));
        }
        let len = u32::try_from(value.len()).map_err(|_| DominoError::invalid("item value too large"))?;
        // SAFETY: buffers valid for the given lengths.
        check(
            unsafe {
                api().NSFItemAppend(self.handle, flags, n.as_ptr() as *const _, n.len() as u16, data_type, value.as_ptr() as *const _, len)
            },
            || format!("cannot write item '{name}'"),
        )
    }

    /// Replaces all items of this name with one new item.
    pub fn replace_raw(&self, name: &str, flags: u16, data_type: u16, value: &[u8]) -> Result<()> {
        self.delete_items(name)?;
        self.append_raw(name, flags, data_type, value)
    }

    pub fn set_text(&self, name: &str, text: &str, summary: bool) -> Result<()> {
        let flags = if summary { domino_sys::ITEM_SUMMARY as u16 } else { 0 };
        self.replace_raw(name, flags, domino_sys::TYPE_TEXT as u16, &crate::lmbcs::to_lmbcs_text(text))
    }

    pub fn set_value(&self, name: &str, value: &ItemValue, flags: u16) -> Result<()> {
        let (dtype, bytes) = item::encode(value)?;
        self.replace_raw(name, flags, dtype, &bytes)
    }
}

impl Drop for Note {
    fn drop(&mut self) {
        // SAFETY: owned note handle.
        unsafe { api().NSFNoteClose(self.handle) };
    }
}

#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub struct NoteSummary {
    pub note_id: String,
    pub unid: String,
    pub note_class: u16,
    pub modified: Option<String>,
    pub created: Option<String>,
    /// Native revision (originator sequence number and time).
    pub revision: String,
}
