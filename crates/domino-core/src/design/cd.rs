//! Composite-data (CD) records used by design notes, in their on-disk (ODS) layout.
//!
//! Only documented records are handled: CDFILEHEADER / CDFILESEGMENT (editods.h) for file
//! based design elements (XPages, custom controls, file resources, style sheets, JavaScript
//! libraries) and the agent action records CDACTIONHEADER, CDACTIONLOTUSSCRIPT and
//! CDACTIONFORMULA (queryods.h). ODS structures are packed little-endian; offsets below follow
//! the header definitions (LSIG = WORD signature + DWORD length, WSIG = WORD + WORD,
//! BSIG = BYTE + BYTE). Records are padded to an even length inside an item.

use crate::error::{DominoError, ErrorCode, Result};

pub const SIG_CD_FILESEGMENT: u8 = 96;
pub const SIG_CD_FILEHEADER: u8 = 97;
pub const SIG_ACTION_HEADER: u8 = 129;
pub const SIG_ACTION_FORMULA: u8 = 132;
pub const SIG_ACTION_LOTUSSCRIPT: u8 = 133;
pub const SIG_CD_BLOBPART: u8 = 220;
pub const SIG_CD_EVENT: u8 = 249;
/// Full WSIG value of SIG_CD_EVENT, used as CDBLOBPART.OwnerSig.
const SIG_CD_EVENT_WORD: u16 = 0xFF00 | SIG_CD_EVENT as u16;
const EVENT_SIZE: usize = 4 + 4 + 2 + 2 + 4 + 2 + 14;
const BLOBPART_SIZE: usize = 4 + 2 + 2 + 2 + 8;
/// BLOBMAX (editods.h): block size used for CDBLOBPART data.
pub const BLOBMAX: usize = 20000;
pub const ACTION_TYPE_FORMULA: u16 = 1;
pub const ACTION_TYPE_LOTUS_SCRIPT: u16 = 3;
pub const ACTION_TYPE_JAVASCRIPT: u16 = 4;

/// ODS sizes of the fixed parts.
pub const FILEHEADER_SIZE: usize = 6 + 2 + 4 + 4 + 4 + 4;
pub const FILESEGMENT_SIZE: usize = 6 + 2 + 2 + 4 + 4;
const ACTION_LS_SIZE: usize = 4 + 4 + 4;
const ACTION_FORMULA_SIZE: usize = 4 + 4 + 2;

/// Largest file segment written (Designer writes segments of this order).
pub const MAX_SEGMENT: usize = 10240;
/// Upper bound for one composite item value written by us.
pub const MAX_ITEM: usize = 60000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SigKind {
    Byte,
    Word,
    Long,
}

/// One CD record: signature byte and the complete record bytes (header included).
#[derive(Debug, Clone, Copy)]
pub struct Record<'a> {
    pub sig: u8,
    pub kind: SigKind,
    pub bytes: &'a [u8],
}

impl Record<'_> {
    pub fn header_len(&self) -> usize {
        match self.kind {
            SigKind::Byte => 2,
            SigKind::Word => 4,
            SigKind::Long => 6,
        }
    }
}

fn u16_at(b: &[u8], o: usize) -> Option<u16> {
    b.get(o..o + 2).map(|s| u16::from_le_bytes([s[0], s[1]]))
}

fn u32_at(b: &[u8], o: usize) -> Option<u32> {
    b.get(o..o + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn bad(msg: &str) -> DominoError {
    DominoError::new(ErrorCode::NativeApiError, format!("unexpected composite data: {msg}"))
}

/// Splits an item value into CD records.
pub fn records(b: &[u8]) -> Result<Vec<Record<'_>>> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos + 2 <= b.len() {
        let sig = b[pos];
        let (kind, len) = match b[pos + 1] {
            0xFF => (SigKind::Word, u16_at(b, pos + 2).ok_or_else(|| bad("truncated WSIG"))? as usize),
            0x00 => (SigKind::Long, u32_at(b, pos + 2).ok_or_else(|| bad("truncated LSIG"))? as usize),
            l => (SigKind::Byte, l as usize),
        };
        let min = match kind {
            SigKind::Byte => 2,
            SigKind::Word => 4,
            SigKind::Long => 6,
        };
        if len < min || pos + len > b.len() {
            return Err(bad("record length out of range"));
        }
        out.push(Record { sig, kind, bytes: &b[pos..pos + len] });
        pos += len + (len & 1);
    }
    Ok(out)
}

/// File content parsed from CDFILEHEADER + CDFILESEGMENT records (one or more items).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileContent {
    pub extension: String,
    pub data: Vec<u8>,
    pub segments: usize,
}

/// Reads file data from the values of all items holding it (in item order).
pub fn read_file(values: &[Vec<u8>], limit: usize) -> Result<FileContent> {
    let mut ext = None;
    let mut expected = 0usize;
    let mut data = Vec::new();
    let mut segments = 0;
    for v in values {
        for r in records(v)? {
            match r.sig {
                SIG_CD_FILEHEADER if r.kind == SigKind::Long => {
                    let b = r.bytes;
                    if b.len() < FILEHEADER_SIZE {
                        return Err(bad("short CDFILEHEADER"));
                    }
                    let ext_len = u16_at(b, 6).unwrap() as usize;
                    expected = u32_at(b, 8).unwrap() as usize;
                    let e = b.get(FILEHEADER_SIZE..FILEHEADER_SIZE + ext_len).ok_or_else(|| bad("CDFILEHEADER extension"))?;
                    ext = Some(String::from_utf8_lossy(e).into_owned());
                    if expected > limit {
                        return Err(DominoError::new(ErrorCode::ResponseTooLarge, format!("file content of {expected} bytes exceeds the limit of {limit} bytes")));
                    }
                    data.reserve(expected);
                }
                SIG_CD_FILESEGMENT if r.kind == SigKind::Long => {
                    let b = r.bytes;
                    if b.len() < FILESEGMENT_SIZE {
                        return Err(bad("short CDFILESEGMENT"));
                    }
                    let size = u16_at(b, 6).unwrap() as usize;
                    let seg = b.get(FILESEGMENT_SIZE..FILESEGMENT_SIZE + size).ok_or_else(|| bad("CDFILESEGMENT data"))?;
                    if data.len() + seg.len() > limit {
                        return Err(DominoError::new(ErrorCode::ResponseTooLarge, format!("file content exceeds the limit of {limit} bytes")));
                    }
                    data.extend_from_slice(seg);
                    segments += 1;
                }
                _ => {}
            }
        }
    }
    let extension = ext.ok_or_else(|| bad("no CDFILEHEADER record"))?;
    if data.len() != expected {
        return Err(bad(&format!("file header announces {expected} bytes but segments hold {}", data.len())));
    }
    Ok(FileContent { extension, data, segments })
}

fn push_lsig(out: &mut Vec<u8>, sig: u8, len: usize) {
    out.push(sig);
    out.push(0);
    out.extend_from_slice(&(len as u32).to_le_bytes());
}

fn pad(out: &mut Vec<u8>) {
    if out.len() % 2 == 1 {
        out.push(0);
    }
}

/// Builds item values (each ≤ [`MAX_ITEM`]) holding `data` as CDFILEHEADER + CDFILESEGMENTs.
pub fn write_file(extension: &str, data: &[u8]) -> Vec<Vec<u8>> {
    let chunks: Vec<&[u8]> = if data.is_empty() { Vec::new() } else { data.chunks(MAX_SEGMENT).collect() };
    let mut items = Vec::new();
    let mut cur = Vec::new();
    let ext = extension.as_bytes();
    push_lsig(&mut cur, SIG_CD_FILEHEADER, FILEHEADER_SIZE + ext.len());
    cur.extend_from_slice(&(ext.len() as u16).to_le_bytes());
    cur.extend_from_slice(&(data.len() as u32).to_le_bytes());
    cur.extend_from_slice(&(chunks.len() as u32).to_le_bytes());
    cur.extend_from_slice(&0u32.to_le_bytes());
    cur.extend_from_slice(&0u32.to_le_bytes());
    cur.extend_from_slice(ext);
    pad(&mut cur);
    for c in chunks {
        let seg_size = c.len() + (c.len() & 1);
        let rec_len = FILESEGMENT_SIZE + seg_size;
        if cur.len() + rec_len > MAX_ITEM {
            items.push(std::mem::take(&mut cur));
        }
        push_lsig(&mut cur, SIG_CD_FILESEGMENT, rec_len);
        cur.extend_from_slice(&(c.len() as u16).to_le_bytes());
        cur.extend_from_slice(&(seg_size as u16).to_le_bytes());
        cur.extend_from_slice(&0u32.to_le_bytes());
        cur.extend_from_slice(&0u32.to_le_bytes());
        cur.extend_from_slice(c);
        pad(&mut cur);
    }
    items.push(cur);
    items
}

/// A CDEVENT record with its action data gathered from the following CDBLOBPART records
/// (JavaScript libraries store their source this way).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventScript {
    pub flags: u32,
    pub event_type: u16,
    pub action_type: u16,
    /// Action bytes exactly as stored (`ActionLength` bytes; may include a trailing NUL).
    pub data: Vec<u8>,
    pub blob_max: u16,
}

/// Reads the first CDEVENT and its blob parts.
pub fn read_event(values: &[Vec<u8>], limit: usize) -> Result<EventScript> {
    let mut ev: Option<EventScript> = None;
    let mut expected = 0usize;
    for v in values {
        for r in records(v)? {
            match (r.sig, r.kind) {
                (SIG_CD_EVENT, SigKind::Word) if ev.is_none() => {
                    let b = r.bytes;
                    if b.len() < EVENT_SIZE {
                        return Err(bad("short CDEVENT"));
                    }
                    if u16_at(b, 16).unwrap() != 0 {
                        return Err(DominoError::unsupported("signed CDEVENT actions are not supported"));
                    }
                    expected = u32_at(b, 12).unwrap() as usize;
                    if expected > limit {
                        return Err(DominoError::new(ErrorCode::ResponseTooLarge, format!("script of {expected} bytes exceeds the limit of {limit} bytes")));
                    }
                    ev = Some(EventScript {
                        flags: u32_at(b, 4).unwrap(),
                        event_type: u16_at(b, 8).unwrap(),
                        action_type: u16_at(b, 10).unwrap(),
                        data: Vec::with_capacity(expected),
                        blob_max: BLOBMAX as u16,
                    });
                }
                (SIG_CD_BLOBPART, SigKind::Word) => {
                    let Some(e) = ev.as_mut() else { continue };
                    let b = r.bytes;
                    if b.len() < BLOBPART_SIZE || u16_at(b, 4).unwrap() != SIG_CD_EVENT_WORD {
                        continue;
                    }
                    let len = u16_at(b, 6).unwrap() as usize;
                    e.blob_max = u16_at(b, 8).unwrap();
                    let d = b.get(BLOBPART_SIZE..BLOBPART_SIZE + len).ok_or_else(|| bad("CDBLOBPART data"))?;
                    e.data.extend_from_slice(d);
                }
                _ => {}
            }
        }
    }
    let mut e = ev.ok_or_else(|| bad("no CDEVENT record"))?;
    // CDBLOBPART.Length counts the filler byte that keeps records word aligned.
    if e.data.len() == expected + 1 {
        e.data.truncate(expected);
    }
    if e.data.len() != expected {
        return Err(bad(&format!("CDEVENT announces {expected} bytes but blob parts hold {}", e.data.len())));
    }
    Ok(e)
}

/// Builds item values for a CDEVENT followed by CDBLOBPART records.
pub fn write_event(e: &EventScript) -> Vec<Vec<u8>> {
    let mut items = Vec::new();
    let mut cur = Vec::new();
    cur.extend_from_slice(&[SIG_CD_EVENT, 0xFF]);
    cur.extend_from_slice(&(EVENT_SIZE as u16).to_le_bytes());
    cur.extend_from_slice(&e.flags.to_le_bytes());
    cur.extend_from_slice(&e.event_type.to_le_bytes());
    cur.extend_from_slice(&e.action_type.to_le_bytes());
    cur.extend_from_slice(&(e.data.len() as u32).to_le_bytes());
    cur.extend_from_slice(&0u16.to_le_bytes());
    cur.extend_from_slice(&[0u8; 14]);
    let max = (e.blob_max as usize).clamp(1, BLOBMAX);
    for c in e.data.chunks(max) {
        // Length includes a filler byte for odd sizes (as written by Designer).
        let len = c.len() + (c.len() & 1);
        let rec_len = BLOBPART_SIZE + len;
        if cur.len() + rec_len > MAX_ITEM {
            items.push(std::mem::take(&mut cur));
        }
        cur.extend_from_slice(&[SIG_CD_BLOBPART, 0xFF]);
        cur.extend_from_slice(&(rec_len as u16).to_le_bytes());
        cur.extend_from_slice(&SIG_CD_EVENT_WORD.to_le_bytes());
        cur.extend_from_slice(&(len as u16).to_le_bytes());
        cur.extend_from_slice(&(max as u16).to_le_bytes());
        cur.extend_from_slice(&[0u8; 8]);
        cur.extend_from_slice(c);
        pad(&mut cur);
    }
    items.push(cur);
    items
}

/// Agent action content of `$AssistAction`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentAction {
    /// LotusScript source (LMBCS bytes) and the record flags.
    LotusScript { flags: u32, script: Vec<u8> },
    /// Compiled formula and the record flags (ACTIONFORMULA_FLAG_*).
    Formula { flags: u32, compiled: Vec<u8> },
    /// Other action types (simple actions, Java) are not decoded.
    Other,
}

/// Decodes the first LotusScript or formula action of an `$AssistAction` value.
pub fn read_action(value: &[u8]) -> Result<AgentAction> {
    let recs = records(value)?;
    if recs.first().map(|r| r.sig) != Some(SIG_ACTION_HEADER) {
        return Err(bad("$AssistAction does not start with CDACTIONHEADER"));
    }
    for r in &recs[1..] {
        let b = r.bytes;
        match (r.sig, r.kind) {
            (SIG_ACTION_LOTUSSCRIPT, SigKind::Word) => {
                let flags = u32_at(b, 4).ok_or_else(|| bad("CDACTIONLOTUSSCRIPT"))?;
                let len = u32_at(b, 8).ok_or_else(|| bad("CDACTIONLOTUSSCRIPT"))? as usize;
                let s = b.get(ACTION_LS_SIZE..ACTION_LS_SIZE + len).ok_or_else(|| bad("CDACTIONLOTUSSCRIPT script"))?;
                return Ok(AgentAction::LotusScript { flags, script: s.to_vec() });
            }
            (SIG_ACTION_FORMULA, SigKind::Word) => {
                let flags = u32_at(b, 4).ok_or_else(|| bad("CDACTIONFORMULA"))?;
                let len = u16_at(b, 8).ok_or_else(|| bad("CDACTIONFORMULA"))? as usize;
                let f = b.get(ACTION_FORMULA_SIZE..ACTION_FORMULA_SIZE + len).ok_or_else(|| bad("CDACTIONFORMULA formula"))?;
                return Ok(AgentAction::Formula { flags, compiled: f.to_vec() });
            }
            _ => {}
        }
    }
    Ok(AgentAction::Other)
}

/// Builds an `$AssistAction` value with one LotusScript or formula action.
pub fn write_action(action: &AgentAction) -> Result<Vec<u8>> {
    let mut out = vec![SIG_ACTION_HEADER, 2];
    match action {
        AgentAction::LotusScript { flags, script } => {
            let len = ACTION_LS_SIZE + script.len();
            if len > u16::MAX as usize {
                return Err(DominoError::invalid(format!("LotusScript agent source is {} bytes; one action record holds at most {}", script.len(), u16::MAX as usize - ACTION_LS_SIZE)));
            }
            out.extend_from_slice(&[SIG_ACTION_LOTUSSCRIPT, 0xFF]);
            out.extend_from_slice(&(len as u16).to_le_bytes());
            out.extend_from_slice(&flags.to_le_bytes());
            out.extend_from_slice(&(script.len() as u32).to_le_bytes());
            out.extend_from_slice(script);
        }
        AgentAction::Formula { flags, compiled } => {
            let len = ACTION_FORMULA_SIZE + compiled.len();
            if len > u16::MAX as usize {
                return Err(DominoError::invalid("compiled formula too large for one action record"));
            }
            out.extend_from_slice(&[SIG_ACTION_FORMULA, 0xFF]);
            out.extend_from_slice(&(len as u16).to_le_bytes());
            out.extend_from_slice(&flags.to_le_bytes());
            out.extend_from_slice(&(compiled.len() as u16).to_le_bytes());
            out.extend_from_slice(compiled);
        }
        AgentAction::Other => return Err(DominoError::unsupported("only LotusScript and formula agent actions can be written")),
    }
    pad(&mut out);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_round_trip() {
        for size in [0usize, 1, 9, 10240, 10241, 70001, 200_000] {
            let data: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
            let items = write_file("xsp", &data);
            assert!(items.iter().all(|i| i.len() <= MAX_ITEM && i.len() % 2 == 0));
            let back = read_file(&items, usize::MAX).unwrap();
            assert_eq!(back.extension, "xsp");
            assert_eq!(back.data, data, "size {size}");
            assert_eq!(back.segments, size.div_ceil(MAX_SEGMENT));
        }
        let items = write_file("css", b"abc");
        assert!(matches!(read_file(&items, 2), Err(e) if e.code == ErrorCode::ResponseTooLarge));
    }

    #[test]
    fn event_round_trip() {
        for size in [0usize, 5, 20000, 20001, 130_000] {
            let data: Vec<u8> = (0..size).map(|i| b'a' + (i % 26) as u8).collect();
            let e = EventScript { flags: 0, event_type: 0, action_type: ACTION_TYPE_JAVASCRIPT, data, blob_max: BLOBMAX as u16 };
            let items = write_event(&e);
            assert!(items.iter().all(|i| i.len() <= MAX_ITEM));
            assert_eq!(read_event(&items, usize::MAX).unwrap(), e, "size {size}");
        }
    }

    #[test]
    fn action_round_trip() {
        let ls = AgentAction::LotusScript { flags: 0, script: b"Sub Initialize\nEnd Sub".to_vec() };
        let v = write_action(&ls).unwrap();
        assert_eq!(&v[..2], &[SIG_ACTION_HEADER, 2]);
        assert_eq!(read_action(&v).unwrap(), ls);
        let f = AgentAction::Formula { flags: 1, compiled: vec![1, 2, 3] };
        assert_eq!(read_action(&write_action(&f).unwrap()).unwrap(), f);
        assert!(read_action(&[1, 2, 3, 4]).is_err());
    }
}
