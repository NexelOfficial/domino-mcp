//! Small formatting helpers shared by the wrappers.

use domino_sys::{TIMEDATE, UNID};

/// NoteIDs are exchanged as 8-digit uppercase hexadecimal strings.
pub fn note_id_hex(id: u32) -> String {
    format!("{id:08X}")
}

/// Parses a NoteID given as hex (`000012FA`, `0x12FA`, `NT000012FA`) or decimal (`#4858`).
pub fn parse_note_id(s: &str) -> Option<u32> {
    let t = s.trim();
    if let Some(dec) = t.strip_prefix('#') {
        return dec.parse().ok();
    }
    let t = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")).unwrap_or(t);
    let t = t.strip_prefix("NT").or_else(|| t.strip_prefix("nt")).unwrap_or(t);
    if t.is_empty() || t.len() > 8 {
        return None;
    }
    u32::from_str_radix(t, 16).ok()
}

/// Formats a UNID as the 32-character hex string Notes displays (File then Note, each as
/// Innards[1] followed by Innards[0]).
pub fn unid_hex(unid: &UNID) -> String {
    format!(
        "{:08X}{:08X}{:08X}{:08X}",
        unid.File.Innards[1], unid.File.Innards[0], unid.Note.Innards[1], unid.Note.Innards[0]
    )
}

/// Parses a 32-character UNID hex string.
pub fn parse_unid(s: &str) -> Option<UNID> {
    let t = s.trim();
    if t.len() != 32 || !t.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let p = |i: usize| u32::from_str_radix(&t[i * 8..i * 8 + 8], 16).ok();
    Some(UNID {
        File: TIMEDATE { Innards: [p(1)?, p(0)?] },
        Note: TIMEDATE { Innards: [p(3)?, p(2)?] },
    })
}

/// Replica IDs / DBIDs are displayed by Notes as `XXXXXXXX:XXXXXXXX` (Innards[1]:Innards[0]).
pub fn timedate_id_hex(td: &TIMEDATE) -> String {
    format!("{:08X}:{:08X}", td.Innards[1], td.Innards[0])
}

pub fn parse_replica_id(s: &str) -> Option<TIMEDATE> {
    let t: String = s.trim().chars().filter(|c| *c != ':').collect();
    if t.len() != 16 || !t.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some(TIMEDATE { Innards: [u32::from_str_radix(&t[8..], 16).ok()?, u32::from_str_radix(&t[..8], 16).ok()?] })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_ids() {
        assert_eq!(note_id_hex(0x12FA), "000012FA");
        assert_eq!(parse_note_id("000012FA"), Some(0x12FA));
        assert_eq!(parse_note_id("0x12fa"), Some(0x12FA));
        assert_eq!(parse_note_id("NT000012FA"), Some(0x12FA));
        assert_eq!(parse_note_id("#4858"), Some(4858));
        assert_eq!(parse_note_id("xyz"), None);
        assert_eq!(parse_note_id("123456789"), None);
    }

    #[test]
    fn unids_round_trip() {
        let s = "0123456789ABCDEF0123456789ABCDEF";
        let u = parse_unid(s).unwrap();
        assert_eq!(unid_hex(&u), s);
        assert!(parse_unid("short").is_none());
    }

    #[test]
    fn replica_ids() {
        let td = parse_replica_id("C1257A2B:00345678").unwrap();
        assert_eq!(timedate_id_hex(&td), "C1257A2B:00345678");
    }
}
