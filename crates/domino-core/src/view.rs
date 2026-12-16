//! Views and folders: design lookup, `$VIEWFORMAT` column metadata and collection reading
//! (`NIFOpenCollection` / `NIFReadEntries` / `NIFFindByKey`).

use domino_sys::{COLLECTIONPOSITION, HCOLLECTION};
use serde::Serialize;
use serde_json::{Map, Value};

use crate::database::Database;
use crate::error::{DominoError, ErrorCode, Result, check};
use crate::item::{self, ItemValue};
use crate::lmbcs::{from_lmbcs, to_lmbcs_z};
use crate::memory::DBlock;
use crate::note::{Note, NoteRef};
use crate::runtime::api;
use crate::util::{note_id_hex, parse_note_id, parse_unid, unid_hex};

/// Resolves a view or folder by name/alias, NoteID or UNID.
pub fn find_view(db: &Database, view: &str) -> Result<u32> {
    let v = view.trim();
    if v.is_empty() {
        return Err(DominoError::invalid("view name is empty"));
    }
    if v.len() == 32 && v.chars().all(|c| c.is_ascii_hexdigit()) {
        if let Some(u) = parse_unid(v) {
            let note = Note::open(db, &NoteRef::Unid(u), 0)?;
            return ensure_view_class(&note).map(|_| note.id());
        }
    }
    if let Some(id) = (v.starts_with("NT") || v.starts_with("0x") || v.starts_with('#')).then(|| parse_note_id(v)).flatten() {
        let note = Note::open(db, &NoteRef::Id(id), 0)?;
        return ensure_view_class(&note).map(|_| id);
    }
    let name = to_lmbcs_z(v);
    let mut id = 0u32;
    // SAFETY: valid db handle, NUL-terminated name and pattern.
    let st = unsafe {
        api().NIFFindDesignNoteExt(
            db.handle(),
            name.as_ptr() as *const _,
            domino_sys::NOTE_CLASS_VIEW as u16,
            domino_sys::DFLAGPAT_VIEWS_AND_FOLDERS.as_ptr() as *const _,
            &mut id,
            0,
        )
    };
    if st != 0 {
        let e = DominoError::native(st, format!("view '{v}' not found"));
        if matches!(domino_sys::err(st) as u32, domino_sys::ERR_NOT_FOUND) {
            return Err(DominoError { code: ErrorCode::DesignNotFound, message: format!("view or folder '{v}' not found"), ..e });
        }
        return Err(e);
    }
    Ok(id)
}

fn ensure_view_class(note: &Note) -> Result<()> {
    if note.class() as u32 & domino_sys::NOTE_CLASS_VIEW == 0 {
        return Err(DominoError::new(ErrorCode::DesignNotFound, format!("note {} is not a view or folder", note_id_hex(note.id()))));
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct ColumnInfo {
    pub index: usize,
    pub title: String,
    /// Programmatic name (item name of the column value).
    pub item_name: String,
    /// Key used for this column in entry `values` (title when unique, otherwise item name).
    pub label: String,
    pub formula: Option<String>,
    pub sorted: bool,
    pub categorized: bool,
    pub descending: bool,
    pub hidden: bool,
    pub response_only: bool,
    pub icon: bool,
    pub resortable: bool,
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct ViewFormat {
    pub columns: Vec<ColumnInfo>,
    pub collapsed_on_open: bool,
    pub flat: bool,
    pub calendar: bool,
}

/// Parses `$VIEWFORMAT` (VIEW_TABLE_FORMAT, VIEW_COLUMN_FORMAT[], then per column: item name,
/// title, compiled formula, constant value), converting fixed structures with `ODSReadMemory`.
pub fn view_format(note: &Note) -> Result<ViewFormat> {
    let Some(item) = note.items_named("$VIEWFORMAT").into_iter().next() else {
        return Err(DominoError::new(ErrorCode::DesignNotFound, "the view note has no $VIEWFORMAT item"));
    };
    let raw = item.raw();
    // SAFETY: ODSLength returns canonical structure sizes.
    let (tlen, clen) = unsafe {
        (
            api().ODSLength(domino_sys::_VIEW_TABLE_FORMAT as u16) as usize,
            api().ODSLength(domino_sys::_VIEW_COLUMN_FORMAT as u16) as usize,
        )
    };
    if raw.len() < tlen {
        return Err(DominoError::internal("$VIEWFORMAT is truncated"));
    }
    let mut table = domino_sys::VIEW_TABLE_FORMAT::default();
    let mut p = raw.as_ptr() as *const std::ffi::c_void;
    // SAFETY: raw holds at least tlen bytes; ODSReadMemory advances p.
    unsafe { api().ODSReadMemory(&mut p as *mut _ as *mut _, domino_sys::_VIEW_TABLE_FORMAT as u16, &mut table as *mut _ as *mut _, 1) };
    let n = table.Columns as usize;
    if raw.len() < tlen + n * clen {
        return Err(DominoError::internal("$VIEWFORMAT column table is truncated"));
    }
    let mut cols = Vec::with_capacity(n);
    for i in 0..n {
        let mut c = domino_sys::VIEW_COLUMN_FORMAT::default();
        let mut cp = raw[tlen + i * clen..].as_ptr() as *const std::ffi::c_void;
        // SAFETY: bounds checked above.
        unsafe { api().ODSReadMemory(&mut cp as *mut _ as *mut _, domino_sys::_VIEW_COLUMN_FORMAT as u16, &mut c as *mut _ as *mut _, 1) };
        cols.push(c);
    }
    let mut off = tlen + n * clen;
    let mut take = |len: usize| -> &[u8] {
        let s = raw.get(off..off + len).unwrap_or(&[]);
        off += len;
        s
    };
    let mut columns = Vec::with_capacity(n);
    for (i, c) in cols.iter().enumerate() {
        let item_name = from_lmbcs(take(c.ItemNameSize as usize));
        let title = from_lmbcs(take(c.TitleSize as usize));
        let formula_bytes = take(c.FormulaSize as usize).to_vec();
        let _constant = take(c.ConstantValueSize as usize);
        let f1 = c.Flags1 as u32;
        columns.push(ColumnInfo {
            index: i,
            title,
            item_name,
            label: String::new(),
            formula: if formula_bytes.is_empty() { None } else { crate::formula::decompile(&formula_bytes, false).ok() },
            sorted: f1 & domino_sys::VCF1_M_Sort != 0,
            categorized: f1 & domino_sys::VCF1_M_SortCategorize != 0,
            descending: f1 & domino_sys::VCF1_M_SortDescending != 0,
            hidden: f1 & domino_sys::VCF1_M_Hidden != 0,
            response_only: f1 & domino_sys::VCF1_M_Response != 0,
            icon: f1 & domino_sys::VCF1_M_Icon != 0,
            resortable: f1 & (domino_sys::VCF1_M_ResortAscending | domino_sys::VCF1_M_ResortDescending) != 0,
        });
    }
    // Labels: the title when it is non-empty and unique, otherwise the programmatic name.
    let titles: Vec<String> = columns.iter().map(|c| c.title.trim().to_string()).collect();
    for c in &mut columns {
        let t = c.title.trim();
        c.label = if !t.is_empty() && titles.iter().filter(|x| x.as_str() == t).count() == 1 { t.to_string() } else { c.item_name.clone() };
    }
    let flags = table.Flags as u32;
    Ok(ViewFormat {
        columns,
        collapsed_on_open: flags & domino_sys::VIEW_TABLE_FLAG_COLLAPSED != 0,
        flat: flags & domino_sys::VIEW_TABLE_FLAG_FLATINDEX != 0,
        calendar: table.Header.ViewStyle as u32 & domino_sys::VIEW_CLASS_MASK == domino_sys::VIEW_CLASS_CALENDAR,
    })
}

/// An open collection (`NIFOpenCollection` / `NIFCloseCollection`). `!Send`.
pub struct Collection {
    handle: HCOLLECTION,
    _not_send: std::marker::PhantomData<*const ()>,
}

impl Collection {
    /// Opens a view's collection. `update` lets NIF bring the index up to date first.
    pub fn open(db: &Database, view_id: u32, update: bool) -> Result<Collection> {
        let mut h: HCOLLECTION = 0;
        let flags = if update { 0 } else { domino_sys::OPEN_NOUPDATE as u16 };
        // SAFETY: valid db handle; optional outputs are NULL.
        check(
            unsafe {
                api().NIFOpenCollection(
                    db.handle(),
                    db.handle(),
                    view_id,
                    flags,
                    0,
                    &mut h,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            },
            || format!("cannot open view {}", note_id_hex(view_id)),
        )?;
        Ok(Collection { handle: h, _not_send: std::marker::PhantomData })
    }

    pub fn update(&self) -> Result<()> {
        // SAFETY: valid collection handle.
        check(unsafe { api().NIFUpdateCollection(self.handle) }, || "cannot refresh the view index".into())
    }

    /// Number of documents in the collection (`NIFGetCollectionData`).
    pub fn doc_count(&self) -> Result<u32> {
        let mut h: domino_sys::DHANDLE = 0;
        // SAFETY: valid collection handle; the returned block is freed by DBlock.
        check(unsafe { api().NIFGetCollectionData(self.handle, &mut h) }, || "NIFGetCollectionData".into())?;
        let block = unsafe { DBlock::from_raw(h) }.ok_or_else(|| DominoError::internal("no collection data"))?;
        Ok(block.with_bytes(4, |b| u32::from_le_bytes(b[..4].try_into().unwrap_or([0; 4]))))
    }

    /// Reads entries. Returns (entries, more_available).
    pub fn read(
        &self,
        pos: &mut COLLECTIONPOSITION,
        skip_nav: u16,
        skip: u32,
        ret_nav: u16,
        count: u32,
        columns: &[ColumnInfo],
    ) -> Result<(Vec<Entry>, bool)> {
        let mask = domino_sys::READ_MASK_NOTEID
            | domino_sys::READ_MASK_NOTEUNID
            | domino_sys::READ_MASK_INDEXCHILDREN
            | domino_sys::READ_MASK_INDEXDESCENDANTS
            | domino_sys::READ_MASK_INDENTLEVELS
            | domino_sys::READ_MASK_INDEXPOSITION
            | domino_sys::READ_MASK_SUMMARYVALUES;
        let mut h: domino_sys::DHANDLE = 0;
        let mut len = 0u16;
        let (mut skipped, mut returned, mut signal) = (0u32, 0u32, 0u16);
        // SAFETY: valid collection handle and outputs; buffer freed by DBlock.
        check(
            unsafe { api().NIFReadEntries(self.handle, pos, skip_nav, skip, ret_nav, count, mask, &mut h, &mut len, &mut skipped, &mut returned, &mut signal) },
            || "cannot read view entries".into(),
        )?;
        let more = signal as u32 & domino_sys::SIGNAL_MORE_TO_DO != 0;
        let Some(block) = (unsafe { DBlock::from_raw(h) }) else { return Ok((Vec::new(), false)) };
        let entries = block.with_bytes(len as usize, |b| parse_entries(b, returned as usize, columns));
        Ok((entries, more))
    }

    /// `NIFFindByKey` on the first sorted columns. Returns the first match position and count.
    pub fn find_by_key(&self, keys: &[ItemValue], partial: bool, case_sensitive: bool) -> Result<Option<(COLLECTIONPOSITION, u32)>> {
        let mut buf = key_buffer(keys)?;
        let mut flags = domino_sys::FIND_FIRST_EQUAL;
        if partial {
            flags |= domino_sys::FIND_PARTIAL;
        }
        if !case_sensitive {
            flags |= domino_sys::FIND_CASE_INSENSITIVE;
        }
        let mut pos = COLLECTIONPOSITION::default();
        let mut num = 0u32;
        // SAFETY: valid collection handle and key buffer.
        let st = unsafe { api().NIFFindByKey(self.handle, buf.as_mut_ptr() as *mut _, flags as u16, &mut pos, &mut num) };
        if st != 0 {
            if domino_sys::err(st) as u32 == domino_sys::ERR_NOT_FOUND {
                return Ok(None);
            }
            return Err(DominoError::native(st, "key lookup failed"));
        }
        Ok(Some((pos, num)))
    }
}

impl Drop for Collection {
    fn drop(&mut self) {
        // SAFETY: owned collection handle.
        unsafe { api().NIFCloseCollection(self.handle) };
    }
}

/// Key buffer for `NIFFindByKey`: ITEM_TABLE, ITEM descriptors (no names), typed values.
fn key_buffer(keys: &[ItemValue]) -> Result<Vec<u8>> {
    if keys.is_empty() {
        return Err(DominoError::invalid("give at least one key"));
    }
    let mut values = Vec::new();
    for k in keys {
        let (t, data) = match k {
            ItemValue::Text { .. } | ItemValue::Number { .. } | ItemValue::Datetime { .. } => item::encode(k)?,
            _ => return Err(DominoError::invalid("keys must be strings, numbers or {\"type\":\"datetime\"} values")),
        };
        let mut v = t.to_le_bytes().to_vec();
        v.extend_from_slice(&data);
        values.push(v);
    }
    let mut out = Vec::new();
    let total = 4 + values.len() * 4 + values.iter().map(|v| v.len()).sum::<usize>();
    let total = u16::try_from(total).map_err(|_| DominoError::invalid("keys are too long"))?;
    out.extend_from_slice(&total.to_le_bytes());
    out.extend_from_slice(&(values.len() as u16).to_le_bytes());
    for v in &values {
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(v.len() as u16).to_le_bytes());
    }
    for v in values {
        out.extend_from_slice(&v);
    }
    Ok(out)
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Entry {
    /// Position in the view, e.g. `2.1` (second top-level entry, first child).
    pub position: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unid: Option<String>,
    pub is_category: bool,
    pub indent: u16,
    pub children: u32,
    pub descendants: u32,
    pub values: Map<String, Value>,
}

fn rd16(b: &[u8], o: usize) -> u16 {
    b.get(o..o + 2).map(|s| u16::from_le_bytes([s[0], s[1]])).unwrap_or(0)
}
fn rd32(b: &[u8], o: usize) -> u32 {
    b.get(o..o + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]])).unwrap_or(0)
}

/// Parses a NIFReadEntries buffer for the mask used in [`Collection::read`]. Per entry, in mask
/// bit order: NOTEID, NOTEUNID, INDEXCHILDREN, INDEXDESCENDANTS, INDENTLEVELS, INDEXPOSITION
/// (COLLECTIONPOSITIONSIZE bytes), SUMMARYVALUES (ITEM_VALUE_TABLE).
fn parse_entries(b: &[u8], count: usize, columns: &[ColumnInfo]) -> Vec<Entry> {
    let mut out = Vec::with_capacity(count);
    let mut o = 0usize;
    for _ in 0..count {
        if o + 4 > b.len() {
            break;
        }
        let id = rd32(b, o);
        o += 4;
        let unid = domino_sys::UNID {
            File: domino_sys::TIMEDATE { Innards: [rd32(b, o), rd32(b, o + 4)] },
            Note: domino_sys::TIMEDATE { Innards: [rd32(b, o + 8), rd32(b, o + 12)] },
        };
        o += 16;
        let children = rd32(b, o);
        let descendants = rd32(b, o + 4);
        o += 8;
        let indent = rd16(b, o);
        o += 2;
        let level = rd16(b, o) as usize;
        let tumblers: Vec<String> = (0..=level).map(|i| rd32(b, o + 4 + i * 4).to_string()).collect();
        o += 4 * (level + 2);
        // ITEM_VALUE_TABLE
        let table_start = o;
        let table_len = rd16(b, o) as usize;
        let items = rd16(b, o + 2) as usize;
        let mut vo = o + 4 + items * 2;
        let mut values = Map::new();
        for i in 0..items {
            let len = rd16(b, o + 4 + i * 2) as usize;
            let label = columns.get(i).map(|c| c.label.clone()).unwrap_or_else(|| format!("${i}"));
            if len >= 2 {
                let t = rd16(b, vo);
                let data = b.get(vo + 2..vo + len).unwrap_or(&[]);
                let v = item::decode_bytes(t, data).to_simple();
                if !(v.is_string() && v.as_str() == Some("")) {
                    values.insert(label, v);
                }
            }
            vo += len;
        }
        o = table_start + table_len.max(4);
        let is_category = id & domino_sys::NOTEID_CATEGORY != 0;
        out.push(Entry {
            position: tumblers.join("."),
            note_id: (!is_category).then(|| note_id_hex(id)),
            unid: (!is_category).then(|| unid_hex(&unid)),
            is_category,
            indent,
            children,
            descendants,
            values,
        });
    }
    out
}

/// Decoded title and aliases of a design note (`$TITLE`, `|`-separated).
pub fn design_names(note: &Note) -> (String, Vec<String>) {
    let title = note.get_text("$TITLE", "|").unwrap_or_default();
    crate::design::split_title(&title)
}
