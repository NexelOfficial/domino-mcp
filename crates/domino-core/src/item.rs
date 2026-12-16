//! Item access and typed value conversion.
//!
//! Values are read from the item's value block (a leading data-type WORD followed by the
//! data). Fixed-layout ODS structures (FILEOBJECT, CD records) are converted with
//! `ODSReadMemory`; simple values (LMBCS text, LIST/RANGE headers of WORDs, NUMBER, TIMEDATE)
//! are read with unaligned little-endian loads, which matches the canonical format on x86_64.

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use domino_sys::{BLOCKID, DHANDLE, TIMEDATE};
use serde::{Deserialize, Serialize};

use crate::error::{DominoError, Result, check};
use crate::lmbcs::{from_lmbcs, from_lmbcs_text, to_lmbcs, to_lmbcs_text};
use crate::memory::DBlock;
use crate::runtime::api;
use crate::time;
use crate::util::unid_hex;

/// A reference to one item of an open note.
#[derive(Debug, Clone)]
pub struct ItemRef {
    pub item_bid: BLOCKID,
    pub value_bid: BLOCKID,
    /// Value length including the leading data-type WORD.
    pub value_len: u32,
    pub data_type: u16,
    pub name: String,
    pub flags: u16,
}

/// `NSFItemQuery`: name, flags, type and value location of an item.
pub fn query(h_note: DHANDLE, item: BLOCKID) -> ItemRef {
    let mut name = vec![0u8; 512];
    let mut name_len = 0u16;
    let mut flags = 0u16;
    let mut dtype = 0u16;
    let mut value = BLOCKID::default();
    let mut vlen = 0u32;
    // SAFETY: buffers and output pointers are valid; name buffer length passed.
    unsafe {
        api().NSFItemQuery(h_note, item, name.as_mut_ptr() as *mut _, name.len() as u16, &mut name_len, &mut flags, &mut dtype, &mut value, &mut vlen)
    };
    let n = (name_len as usize).min(name.len());
    ItemRef { item_bid: item, value_bid: value, value_len: vlen, data_type: dtype, name: from_lmbcs(&name[..n]), flags }
}

impl ItemRef {
    /// Copies the raw value bytes, excluding the leading data-type WORD.
    pub fn raw(&self) -> Vec<u8> {
        if self.value_len < 2 {
            return Vec::new();
        }
        // SAFETY: the value block is locked for the copy (OSLockBlock = OSLockObject(pool) +
        // block offset) and is value_len bytes long.
        unsafe {
            let base = api().OSLockObject(self.value_bid.pool) as *const u8;
            let p = base.add(self.value_bid.block as usize);
            let v = std::slice::from_raw_parts(p.add(2), self.value_len as usize - 2).to_vec();
            api().OSUnlockObject(self.value_bid.pool);
            v
        }
    }

    pub fn size(&self) -> usize {
        self.value_len.saturating_sub(2) as usize
    }

    pub fn flag_names(&self) -> Vec<String> {
        flag_names(self.flags)
    }

    pub fn decode(&self, h_note: DHANDLE) -> ItemValue {
        decode_with(self, h_note, &DecodeOptions::default())
    }

    /// Plain-text rendering of any item through `ConvertItemToText` (used for rich text).
    pub fn to_plain_text(&self) -> Result<String> {
        let mut h: DHANDLE = 0;
        let mut len = 0u32;
        let delim = b"\n\0";
        // SAFETY: value block id and length come from NSFItemQuery; the returned buffer is
        // owned by DBlock and freed with OSMemFree. CharsPerLine must be non-zero (0 never
        // returns); the maximum avoids wrapping paragraphs.
        check(
            unsafe { api().ConvertItemToText(self.value_bid, self.value_len, delim.as_ptr() as *const _, u16::MAX, &mut h, &mut len, 0) },
            || format!("cannot convert item '{}' to text", self.name),
        )?;
        let Some(block) = (unsafe { DBlock::from_raw(h) }) else { return Ok(String::new()) };
        Ok(block.with_bytes(len as usize, from_lmbcs))
    }
}

pub const FLAG_NAMES: &[(u32, &str)] = &[
    (domino_sys::ITEM_SUMMARY, "summary"),
    (domino_sys::ITEM_NAMES, "names"),
    (domino_sys::ITEM_READERS, "readers"),
    (domino_sys::ITEM_READWRITERS, "authors"),
    (domino_sys::ITEM_PROTECTED, "protected"),
    // Included in the document signature when the document is signed.
    (domino_sys::ITEM_SIGN, "sign"),
    // Encrypted when the document is encrypted (not a statement that it is encrypted now).
    (domino_sys::ITEM_SEAL, "seal"),
    (domino_sys::ITEM_PLACEHOLDER, "placeholder"),
];

pub fn flag_names(flags: u16) -> Vec<String> {
    FLAG_NAMES.iter().filter(|(b, _)| flags as u32 & b != 0).map(|(_, n)| n.to_string()).collect()
}

pub fn parse_flags(names: &[String]) -> Result<u16> {
    let mut f = 0u16;
    for n in names {
        let bit = FLAG_NAMES
            .iter()
            .find(|(_, name)| name.eq_ignore_ascii_case(n))
            .map(|(b, _)| *b as u16)
            .ok_or_else(|| DominoError::invalid(format!("unknown item flag '{n}'; known: summary, names, readers, authors, protected, sign, seal, placeholder")))?;
        f |= bit;
    }
    Ok(f)
}

/// Readable name of a native item data type.
pub fn type_name(t: u16) -> &'static str {
    match t as u32 {
        domino_sys::TYPE_TEXT => "text",
        domino_sys::TYPE_TEXT_LIST => "text_list",
        domino_sys::TYPE_NUMBER => "number",
        domino_sys::TYPE_NUMBER_RANGE => "number_list",
        domino_sys::TYPE_TIME => "datetime",
        domino_sys::TYPE_TIME_RANGE => "datetime_list",
        domino_sys::TYPE_COMPOSITE => "rich_text",
        domino_sys::TYPE_OBJECT => "object",
        domino_sys::TYPE_NOTEREF_LIST => "note_ref_list",
        domino_sys::TYPE_NOTELINK_LIST => "note_link_list",
        domino_sys::TYPE_MIME_PART => "mime_part",
        domino_sys::TYPE_FORMULA => "formula",
        domino_sys::TYPE_USERID => "user_id",
        domino_sys::TYPE_COLLATION => "collation",
        domino_sys::TYPE_VIEW_FORMAT => "view_format",
        domino_sys::TYPE_ICON => "icon",
        domino_sys::TYPE_SIGNATURE => "signature",
        domino_sys::TYPE_SEAL => "seal",
        domino_sys::TYPE_SEALDATA => "seal_data",
        domino_sys::TYPE_SEAL_LIST => "seal_list",
        domino_sys::TYPE_HIGHLIGHTS => "highlights",
        domino_sys::TYPE_USERDATA => "user_data",
        domino_sys::TYPE_QUERY => "query",
        domino_sys::TYPE_ACTION => "action",
        domino_sys::TYPE_ASSISTANT_INFO => "assistant_info",
        domino_sys::TYPE_LSOBJECT => "lotusscript_object",
        domino_sys::TYPE_HTML => "html",
        domino_sys::TYPE_SCHED_LIST => "schedule_list",
        domino_sys::TYPE_CALENDAR_FORMAT => "calendar_format",
        domino_sys::TYPE_ERROR => "error",
        domino_sys::TYPE_UNAVAILABLE => "unavailable",
        _ => "other",
    }
}

pub const SECURITY_FLAGS: u16 = (domino_sys::ITEM_READERS | domino_sys::ITEM_READWRITERS) as u16;

/// Typed item value. `type` mirrors the native data type; names/readers/authors items are
/// text lists whose role is given by the item flags (`names`, `readers`, `authors`).
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ItemValue {
    Text { value: String },
    TextList { value: Vec<String> },
    Number { value: f64 },
    NumberList {
        value: Vec<f64>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        ranges: Vec<[f64; 2]>,
    },
    /// ISO-8601 (`2024-01-31T12:00:00Z`, or `2024-01-31` for date-only values).
    Datetime { value: String },
    DatetimeList {
        value: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        ranges: Vec<[String; 2]>,
    },
    /// Write-only convenience: a text list stored with the `names` flag.
    Names { value: Vec<String> },
    /// Write-only convenience: a text list stored with the `readers` flag.
    Readers { value: Vec<String> },
    /// Write-only convenience: a text list stored with the `authors` flag.
    Authors { value: Vec<String> },
    /// Rich text (TYPE_COMPOSITE). `text` is a plain rendering; `raw_base64` carries the exact
    /// CD records when requested and can be written back unchanged.
    RichText {
        #[serde(default)]
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        raw_base64: Option<String>,
    },
    /// File attachment object (`$FILE`). Read-only here; use the attachment tools to change.
    Attachment {
        file_name: String,
        size: u64,
        created: Option<String>,
        modified: Option<String>,
        compressed: bool,
    },
    /// Response references (`$REF`): UNIDs.
    NoteRefList { value: Vec<String> },
    /// MIME part (TYPE_MIME_PART), raw bytes.
    Mime { base64: String, size: usize },
    /// Any other native type, as raw bytes (without the type WORD).
    Binary {
        type_code: u16,
        base64: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<usize>,
    },
}

impl ItemValue {
    pub fn as_text(&self, sep: &str) -> Option<String> {
        match self {
            ItemValue::Text { value } => Some(value.clone()),
            ItemValue::TextList { value } | ItemValue::Names { value } | ItemValue::Readers { value } | ItemValue::Authors { value } => {
                Some(value.join(sep))
            }
            ItemValue::RichText { text, .. } => Some(text.clone()),
            ItemValue::Number { value } => Some(value.to_string()),
            ItemValue::Datetime { value } => Some(value.clone()),
            _ => None,
        }
    }

    pub fn as_list(&self) -> Vec<String> {
        match self {
            ItemValue::TextList { value } | ItemValue::Names { value } | ItemValue::Readers { value } | ItemValue::Authors { value } => value.clone(),
            ItemValue::Text { value } => vec![value.clone()],
            other => other.as_text(", ").into_iter().collect(),
        }
    }

    /// Converts to the simplified JSON form used for ordinary documents.
    pub fn to_simple(&self) -> serde_json::Value {
        use serde_json::json;
        // Whole numbers are rendered as JSON integers (Notes stores all numbers as doubles).
        fn num(n: f64) -> serde_json::Value {
            if n.fract() == 0.0 && n.abs() < 9.0e15 { json!(n as i64) } else { json!(n) }
        }
        match self {
            ItemValue::Text { value } => json!(value),
            ItemValue::TextList { value } | ItemValue::Names { value } | ItemValue::Readers { value } | ItemValue::Authors { value } => {
                if value.len() == 1 { json!(value[0]) } else { json!(value) }
            }
            ItemValue::Number { value } => num(*value),
            ItemValue::NumberList { value, ranges } if ranges.is_empty() => {
                if value.len() == 1 { num(value[0]) } else { serde_json::Value::Array(value.iter().map(|n| num(*n)).collect()) }
            }
            ItemValue::Datetime { value } => json!(value),
            ItemValue::DatetimeList { value, ranges } if ranges.is_empty() => {
                if value.len() == 1 { json!(value[0]) } else { json!(value) }
            }
            ItemValue::RichText { text, .. } => json!(text),
            ItemValue::NoteRefList { value } => json!(value),
            other => serde_json::to_value(other).unwrap_or(serde_json::Value::Null),
        }
    }

    /// Default item flags for a newly created item of this value.
    pub fn default_flags(&self) -> u16 {
        let base = match self {
            ItemValue::RichText { .. } | ItemValue::Mime { .. } | ItemValue::Binary { .. } | ItemValue::Attachment { .. } => 0,
            _ => domino_sys::ITEM_SUMMARY,
        };
        let role = match self {
            ItemValue::Names { .. } => domino_sys::ITEM_NAMES,
            ItemValue::Readers { .. } => domino_sys::ITEM_READERS | domino_sys::ITEM_NAMES,
            ItemValue::Authors { .. } => domino_sys::ITEM_READWRITERS | domino_sys::ITEM_NAMES,
            _ => 0,
        };
        (base | role) as u16
    }

    /// Flags that this value requires (role flags of names/readers/authors).
    pub fn role_flags(&self) -> u16 {
        (match self {
            ItemValue::Names { .. } => domino_sys::ITEM_NAMES,
            ItemValue::Readers { .. } => domino_sys::ITEM_READERS | domino_sys::ITEM_NAMES,
            ItemValue::Authors { .. } => domino_sys::ITEM_READWRITERS | domino_sys::ITEM_NAMES,
            _ => 0,
        }) as u16
    }

    /// Infers a typed value from simplified JSON: strings -> text, numbers -> number,
    /// arrays of strings -> text list, arrays of numbers -> number list, objects with a `type`
    /// field -> the typed form.
    pub fn from_simple(v: &serde_json::Value) -> Result<ItemValue> {
        use serde_json::Value;
        Ok(match v {
            Value::String(s) => ItemValue::Text { value: s.clone() },
            Value::Number(n) => ItemValue::Number { value: n.as_f64().unwrap_or(0.0) },
            Value::Bool(b) => ItemValue::Text { value: if *b { "1".into() } else { "0".into() } },
            Value::Array(a) if a.iter().all(|x| x.is_string()) => {
                ItemValue::TextList { value: a.iter().map(|x| x.as_str().unwrap_or_default().to_string()).collect() }
            }
            Value::Array(a) if a.iter().all(|x| x.is_number()) => {
                ItemValue::NumberList { value: a.iter().map(|x| x.as_f64().unwrap_or(0.0)).collect(), ranges: vec![] }
            }
            Value::Object(_) => serde_json::from_value(v.clone())
                .map_err(|e| DominoError::invalid(format!("invalid typed item value: {e}")))?,
            Value::Null => return Err(DominoError::invalid("null is not a valid item value; use document_remove_item to delete")),
            Value::Array(_) => return Err(DominoError::invalid("arrays must contain only strings or only numbers")),
        })
    }
}

#[derive(Debug, Clone, Default)]
pub struct DecodeOptions {
    pub include_raw_rich_text: bool,
    pub max_value_bytes: Option<usize>,
}

fn rd_u16(b: &[u8], off: usize) -> Option<u16> {
    b.get(off..off + 2).map(|s| u16::from_le_bytes([s[0], s[1]]))
}
fn rd_u32(b: &[u8], off: usize) -> Option<u32> {
    b.get(off..off + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}
fn rd_f64(b: &[u8], off: usize) -> Option<f64> {
    b.get(off..off + 8).map(|s| f64::from_le_bytes(s.try_into().unwrap()))
}
fn rd_td(b: &[u8], off: usize) -> Option<TIMEDATE> {
    Some(TIMEDATE { Innards: [rd_u32(b, off)?, rd_u32(b, off + 4)?] })
}
fn td_str(td: &TIMEDATE) -> String {
    time::to_iso(td).unwrap_or_default()
}

/// Decodes TYPE_TEXT_LIST data: LIST header, WORD lengths, then the strings.
pub fn decode_text_list(b: &[u8]) -> Vec<String> {
    let Some(n) = rd_u16(b, 0) else { return vec![] };
    let n = n as usize;
    let mut off = 2 + n * 2;
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let len = rd_u16(b, 2 + i * 2).unwrap_or(0) as usize;
        let s = b.get(off..off + len).unwrap_or(&[]);
        out.push(from_lmbcs_text(s));
        off += len;
    }
    out
}

/// Decodes a simple value (text, number, time, lists, note references) from its data bytes
/// (without the type WORD). Used for item values and view/summary buffers.
pub fn decode_bytes(data_type: u16, b: &[u8]) -> ItemValue {
    match data_type as u32 {
        domino_sys::TYPE_TEXT => ItemValue::Text { value: from_lmbcs_text(b) },
        domino_sys::TYPE_TEXT_LIST => ItemValue::TextList { value: decode_text_list(b) },
        domino_sys::TYPE_NUMBER => ItemValue::Number { value: rd_f64(b, 0).unwrap_or(0.0) },
        domino_sys::TYPE_NUMBER_RANGE => {
            let n = rd_u16(b, 0).unwrap_or(0) as usize;
            let r = rd_u16(b, 2).unwrap_or(0) as usize;
            let value = (0..n).filter_map(|i| rd_f64(b, 4 + i * 8)).collect();
            let base = 4 + n * 8;
            let ranges = (0..r).filter_map(|i| Some([rd_f64(b, base + i * 16)?, rd_f64(b, base + i * 16 + 8)?])).collect();
            ItemValue::NumberList { value, ranges }
        }
        domino_sys::TYPE_TIME => ItemValue::Datetime { value: rd_td(b, 0).map(|t| td_str(&t)).unwrap_or_default() },
        domino_sys::TYPE_TIME_RANGE => {
            let n = rd_u16(b, 0).unwrap_or(0) as usize;
            let r = rd_u16(b, 2).unwrap_or(0) as usize;
            let value = (0..n).filter_map(|i| rd_td(b, 4 + i * 8)).map(|t| td_str(&t)).collect();
            let base = 4 + n * 8;
            let ranges = (0..r)
                .filter_map(|i| Some([td_str(&rd_td(b, base + i * 16)?), td_str(&rd_td(b, base + i * 16 + 8)?)]))
                .collect();
            ItemValue::DatetimeList { value, ranges }
        }
        domino_sys::TYPE_NOTEREF_LIST => {
            let n = rd_u16(b, 0).unwrap_or(0) as usize;
            let value = (0..n)
                .filter_map(|i| {
                    let o = 2 + i * 16;
                    Some(unid_hex(&domino_sys::UNID { File: rd_td(b, o)?, Note: rd_td(b, o + 8)? }))
                })
                .collect();
            ItemValue::NoteRefList { value }
        }
        _ => ItemValue::Binary { type_code: data_type, base64: B64.encode(b), size: Some(b.len()) },
    }
}

pub fn decode_with(item: &ItemRef, h_note: DHANDLE, opts: &DecodeOptions) -> ItemValue {
    let t = item.data_type as u32;
    if let Some(max) = opts.max_value_bytes {
        if item.size() > max && t != domino_sys::TYPE_COMPOSITE && t != domino_sys::TYPE_OBJECT {
            return ItemValue::Binary { type_code: item.data_type, base64: String::new(), size: Some(item.size()) };
        }
    }
    match t {
        domino_sys::TYPE_TEXT
        | domino_sys::TYPE_TEXT_LIST
        | domino_sys::TYPE_NUMBER
        | domino_sys::TYPE_NUMBER_RANGE
        | domino_sys::TYPE_TIME
        | domino_sys::TYPE_TIME_RANGE
        | domino_sys::TYPE_NOTEREF_LIST => decode_bytes(item.data_type, &item.raw()),
        domino_sys::TYPE_COMPOSITE => {
            let text = item.to_plain_text().unwrap_or_default();
            let raw_base64 = opts.include_raw_rich_text.then(|| B64.encode(item.raw()));
            ItemValue::RichText { text, raw_base64 }
        }
        domino_sys::TYPE_OBJECT => match file_object(item) {
            Some(f) => ItemValue::Attachment {
                file_name: f.file_name,
                size: f.size,
                created: f.created,
                modified: f.modified,
                compressed: f.compressed,
            },
            None => ItemValue::Binary { type_code: item.data_type, base64: B64.encode(item.raw()), size: Some(item.size()) },
        },
        domino_sys::TYPE_MIME_PART => {
            let raw = item.raw();
            ItemValue::Mime { size: raw.len(), base64: B64.encode(raw) }
        }
        _ => {
            let _ = h_note;
            let raw = item.raw();
            ItemValue::Binary { type_code: item.data_type, size: Some(raw.len()), base64: B64.encode(raw) }
        }
    }
}

/// Attachment metadata from a `$FILE` object item.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct FileObjectInfo {
    pub file_name: String,
    pub size: u64,
    pub created: Option<String>,
    pub modified: Option<String>,
    pub compressed: bool,
    pub host_type: u16,
}

/// Reads a FILEOBJECT (converted from canonical format with `ODSReadMemory`).
pub fn file_object(item: &ItemRef) -> Option<FileObjectInfo> {
    if item.data_type as u32 != domino_sys::TYPE_OBJECT {
        return None;
    }
    let raw = item.raw();
    // SAFETY: ODSLength reports the canonical size of FILEOBJECT; we check the buffer is large
    // enough before ODSReadMemory reads from it.
    let ods_len = unsafe { api().ODSLength(domino_sys::_FILEOBJECT as u16) } as usize;
    if raw.len() < ods_len {
        return None;
    }
    let mut fo = domino_sys::FILEOBJECT::default();
    let mut p = raw.as_ptr() as *const std::ffi::c_void;
    // SAFETY: p points into `raw` with at least ods_len bytes; ODSReadMemory advances p.
    unsafe { api().ODSReadMemory(&mut p as *mut _ as *mut _, domino_sys::_FILEOBJECT as u16, &mut fo as *mut _ as *mut _, 1) };
    if fo.Header.ObjectType as u32 != domino_sys::OBJECT_FILE {
        return None;
    }
    let name_start = ods_len;
    let name_end = (name_start + fo.FileNameLength as usize).min(raw.len());
    Some(FileObjectInfo {
        file_name: from_lmbcs(&raw[name_start..name_end]),
        size: fo.FileSize as u64,
        created: time::to_iso(&fo.FileCreated),
        modified: time::to_iso(&fo.FileModified),
        compressed: fo.CompressionType != 0,
        host_type: fo.HostType,
    })
}

/// Encodes a typed value into (data type, value bytes without the type WORD).
pub fn encode(v: &ItemValue) -> Result<(u16, Vec<u8>)> {
    fn text_list(items: &[String]) -> Result<Vec<u8>> {
        if items.len() > u16::MAX as usize {
            return Err(DominoError::invalid("too many list entries"));
        }
        let encoded: Vec<Vec<u8>> = items.iter().map(|s| to_lmbcs_text(s)).collect();
        let mut out = Vec::new();
        out.extend_from_slice(&(items.len() as u16).to_le_bytes());
        for e in &encoded {
            let len = u16::try_from(e.len()).map_err(|_| DominoError::invalid("text list entry longer than 65535 bytes"))?;
            out.extend_from_slice(&len.to_le_bytes());
        }
        for e in encoded {
            out.extend_from_slice(&e);
        }
        Ok(out)
    }
    fn td_bytes(td: &TIMEDATE) -> [u8; 8] {
        let mut b = [0u8; 8];
        b[..4].copy_from_slice(&td.Innards[0].to_le_bytes());
        b[4..].copy_from_slice(&td.Innards[1].to_le_bytes());
        b
    }
    Ok(match v {
        ItemValue::Text { value } => (domino_sys::TYPE_TEXT as u16, to_lmbcs_text(value)),
        ItemValue::TextList { value } | ItemValue::Names { value } | ItemValue::Readers { value } | ItemValue::Authors { value } => {
            (domino_sys::TYPE_TEXT_LIST as u16, text_list(value)?)
        }
        ItemValue::Number { value } => (domino_sys::TYPE_NUMBER as u16, value.to_le_bytes().to_vec()),
        ItemValue::NumberList { value, ranges } => {
            let mut out = Vec::new();
            out.extend_from_slice(&(value.len() as u16).to_le_bytes());
            out.extend_from_slice(&(ranges.len() as u16).to_le_bytes());
            for n in value {
                out.extend_from_slice(&n.to_le_bytes());
            }
            for [a, b] in ranges {
                out.extend_from_slice(&a.to_le_bytes());
                out.extend_from_slice(&b.to_le_bytes());
            }
            (domino_sys::TYPE_NUMBER_RANGE as u16, out)
        }
        ItemValue::Datetime { value } => (domino_sys::TYPE_TIME as u16, td_bytes(&time::from_iso(value)?).to_vec()),
        ItemValue::DatetimeList { value, ranges } => {
            let mut out = Vec::new();
            out.extend_from_slice(&(value.len() as u16).to_le_bytes());
            out.extend_from_slice(&(ranges.len() as u16).to_le_bytes());
            for s in value {
                out.extend_from_slice(&td_bytes(&time::from_iso(s)?));
            }
            for [a, b] in ranges {
                out.extend_from_slice(&td_bytes(&time::from_iso(a)?));
                out.extend_from_slice(&td_bytes(&time::from_iso(b)?));
            }
            (domino_sys::TYPE_TIME_RANGE as u16, out)
        }
        ItemValue::RichText { raw_base64: Some(b64), .. } => (
            domino_sys::TYPE_COMPOSITE as u16,
            B64.decode(b64).map_err(|e| DominoError::invalid(format!("invalid raw_base64: {e}")))?,
        ),
        ItemValue::RichText { raw_base64: None, .. } => {
            return Err(DominoError::internal("plain-text rich text is written with CompoundText, not encode()"));
        }
        ItemValue::NoteRefList { value } => {
            let mut out = Vec::new();
            out.extend_from_slice(&(value.len() as u16).to_le_bytes());
            for u in value {
                let unid = crate::util::parse_unid(u).ok_or_else(|| DominoError::invalid(format!("invalid UNID '{u}'")))?;
                out.extend_from_slice(&td_bytes(&unid.File));
                out.extend_from_slice(&td_bytes(&unid.Note));
            }
            (domino_sys::TYPE_NOTEREF_LIST as u16, out)
        }
        ItemValue::Binary { type_code, base64, .. } => {
            (*type_code, B64.decode(base64).map_err(|e| DominoError::invalid(format!("invalid base64: {e}")))?)
        }
        ItemValue::Mime { .. } => return Err(DominoError::unsupported("writing MIME parts is not supported; use rich text or text items")),
        ItemValue::Attachment { .. } => return Err(DominoError::invalid("attachments are added with document_add_attachment")),
    })
}

/// Writes plain text as a rich text item using the documented CompoundText API.
pub fn write_rich_text(h_note: DHANDLE, name: &str, text: &str) -> Result<()> {
    let mut cname = to_lmbcs(name);
    cname.push(0);
    let mut h: DHANDLE = 0;
    // SAFETY: valid note handle and NUL-terminated item name.
    check(unsafe { api().CompoundTextCreate(h_note, cname.as_mut_ptr() as *mut _, &mut h) }, || "CompoundTextCreate".into())?;
    let mut body = to_lmbcs(&text.replace("\r\n", "\n"));
    let mut delim = b"\n\0".to_vec();
    // DEFAULT_FONT_ID = FontSetFaceID(FontSetSize(NULLFONTID,10),FONT_FACE_SWISS) (fontid.h).
    let default_font: u32 = (10 << domino_sys::FONT_SIZE_SHIFT) | (domino_sys::FONT_FACE_SWISS << domino_sys::FONT_FACE_SHIFT);
    // SAFETY: valid compound handle and buffers; style 0 is the default paragraph style.
    let st = unsafe {
        api().CompoundTextAddTextExt(
            h,
            0,
            default_font,
            body.as_mut_ptr() as *mut _,
            body.len() as u32,
            delim.as_mut_ptr() as *mut _,
            domino_sys::COMP_PRESERVE_LINES,
            std::ptr::null_mut(),
        )
    };
    if st != 0 {
        // SAFETY: discard the unfinished compound text context.
        unsafe { api().CompoundTextDiscard(h) };
        return check(st, || "CompoundTextAddTextExt".into());
    }
    // SAFETY: closing writes the item into the note (no return buffer requested).
    check(unsafe { api().CompoundTextClose(h, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), 0) }, || {
        "CompoundTextClose".into()
    })
}

/// Lossless item representation used by `document_list_items` and typed document reads.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct ItemData {
    pub name: String,
    pub native_type: &'static str,
    pub type_code: u16,
    pub flags: Vec<String>,
    pub size: usize,
    #[serde(flatten)]
    pub value: ItemValue,
}

impl ItemData {
    pub fn from_ref(item: &ItemRef, h_note: DHANDLE, opts: &DecodeOptions) -> Self {
        ItemData {
            name: item.name.clone(),
            native_type: type_name(item.data_type),
            type_code: item.data_type,
            flags: item.flag_names(),
            size: item.size(),
            value: decode_with(item, h_note, opts),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_list_layout() {
        // Without a runtime, ASCII passes through the LMBCS conversion unchanged.
        let (t, b) = encode(&ItemValue::TextList { value: vec!["ab".into(), "c".into()] }).unwrap();
        assert_eq!(t as u32, domino_sys::TYPE_TEXT_LIST);
        assert_eq!(b, vec![2, 0, 2, 0, 1, 0, b'a', b'b', b'c']);
        assert_eq!(decode_text_list(&b), vec!["ab".to_string(), "c".to_string()]);
    }

    #[test]
    fn number_list_layout() {
        let (t, b) = encode(&ItemValue::NumberList { value: vec![1.0, 2.5], ranges: vec![] }).unwrap();
        assert_eq!(t as u32, domino_sys::TYPE_NUMBER_RANGE);
        assert_eq!(&b[..4], &[2, 0, 0, 0]);
        assert_eq!(b.len(), 4 + 16);
    }

    #[test]
    fn simple_inference() {
        assert_eq!(ItemValue::from_simple(&serde_json::json!("x")).unwrap(), ItemValue::Text { value: "x".into() });
        assert_eq!(ItemValue::from_simple(&serde_json::json!(3)).unwrap(), ItemValue::Number { value: 3.0 });
        assert_eq!(
            ItemValue::from_simple(&serde_json::json!(["a", "b"])).unwrap(),
            ItemValue::TextList { value: vec!["a".into(), "b".into()] }
        );
        assert_eq!(
            ItemValue::from_simple(&serde_json::json!({"type": "readers", "value": ["[Admin]"]})).unwrap(),
            ItemValue::Readers { value: vec!["[Admin]".into()] }
        );
        assert!(ItemValue::from_simple(&serde_json::json!(null)).is_err());
    }

    #[test]
    fn flags_round_trip() {
        let f = parse_flags(&["summary".into(), "readers".into()]).unwrap();
        assert_eq!(flag_names(f), vec!["summary".to_string(), "readers".to_string()]);
    }
}
