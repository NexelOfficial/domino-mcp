//! UTF-8 <-> LMBCS conversion through the runtime's `OSTranslate32` / `OSTranslate`
//! (`OS_TRANSLATE_UTF8_TO_LMBCS` / `OS_TRANSLATE_LMBCS_TO_UTF8`).
//!
//! Printable 7-bit ASCII (0x20..=0x7E) is identical in LMBCS and UTF-8 and is passed through
//! without a native call; control characters and everything else go through the runtime.

use crate::runtime;

const UTF8_TO_LMBCS: u16 = domino_sys::OS_TRANSLATE_UTF8_TO_LMBCS as u16;
const LMBCS_TO_UTF8: u16 = domino_sys::OS_TRANSLATE_LMBCS_TO_UTF8 as u16;

fn is_plain_ascii(bytes: &[u8]) -> bool {
    bytes.iter().all(|&b| (0x20..=0x7e).contains(&b))
}

fn translate(mode: u16, input: &[u8]) -> Vec<u8> {
    if input.is_empty() {
        return Vec::new();
    }
    let Some(api) = runtime::try_api() else {
        // Before the runtime is loaded (unit tests) only lossless ASCII can be handled.
        return input.to_vec();
    };
    // Worst cases: one UTF-8 byte -> up to 3 LMBCS bytes is not possible (ASCII maps 1:1),
    // two-byte UTF-8 -> 3 LMBCS bytes, one LMBCS byte -> up to 3 UTF-8 bytes. 3x + slack is safe.
    let cap = input.len().saturating_mul(3) + 16;
    let mut out = vec![0u8; cap];
    if api.OSTranslate32.is_ok() && cap <= u32::MAX as usize {
        // SAFETY: input/output buffers are valid for the lengths passed.
        let n = unsafe {
            api.OSTranslate32(mode, input.as_ptr() as *const _, input.len() as u32, out.as_mut_ptr() as *mut _, cap as u32)
        };
        out.truncate((n as usize).min(cap));
        return out;
    }
    // OSTranslate works on 16-bit lengths; translate in chunks split on safe boundaries.
    let mut result = Vec::with_capacity(input.len());
    for chunk in split_chunks(mode, input, 16_000) {
        let cap = chunk.len() * 3 + 16;
        let mut buf = vec![0u8; cap];
        // SAFETY: lengths fit in u16 by construction.
        let n = unsafe { api.OSTranslate(mode, chunk.as_ptr() as *const _, chunk.len() as u16, buf.as_mut_ptr() as *mut _, cap as u16) };
        result.extend_from_slice(&buf[..(n as usize).min(cap)]);
    }
    result
}

/// Splits input into chunks no larger than `max` without cutting a character in half.
fn split_chunks(mode: u16, input: &[u8], max: usize) -> Vec<&[u8]> {
    let mut chunks = Vec::new();
    let mut start = 0;
    while start < input.len() {
        let mut end = (start + max).min(input.len());
        if end < input.len() {
            if mode == UTF8_TO_LMBCS {
                // Back up to a UTF-8 character boundary.
                while end > start && (input[end] & 0xC0) == 0x80 {
                    end -= 1;
                }
            } else {
                // LMBCS: back up to just after an ASCII byte (0x20..0x7F); group bytes and their
                // trailing bytes are never in that range at a character start, so this is safe.
                while end > start && !(0x20..0x80).contains(&input[end - 1]) {
                    end -= 1;
                }
                if end == start {
                    end = (start + max).min(input.len());
                }
            }
        }
        chunks.push(&input[start..end]);
        start = end;
    }
    chunks
}

/// Converts a UTF-8 string to LMBCS (no terminator).
pub fn to_lmbcs(s: &str) -> Vec<u8> {
    if is_plain_ascii(s.as_bytes()) {
        return s.as_bytes().to_vec();
    }
    translate(UTF8_TO_LMBCS, s.as_bytes())
}

/// Converts a UTF-8 string to NUL-terminated LMBCS for C API string parameters.
pub fn to_lmbcs_z(s: &str) -> Vec<u8> {
    let mut v = to_lmbcs(s);
    v.retain(|&b| b != 0);
    v.push(0);
    v
}

/// Converts LMBCS bytes to a UTF-8 string.
pub fn from_lmbcs(bytes: &[u8]) -> String {
    if is_plain_ascii(bytes) {
        // SAFETY: printable ASCII is valid UTF-8.
        return unsafe { String::from_utf8_unchecked(bytes.to_vec()) };
    }
    let out = translate(LMBCS_TO_UTF8, bytes);
    String::from_utf8(out).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

/// Converts a NUL-terminated LMBCS buffer (stopping at the first NUL) to UTF-8.
pub fn from_lmbcs_z(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    from_lmbcs(&bytes[..end])
}

/// Reads text item content. Notes stores line breaks inside TYPE_TEXT values as NUL bytes;
/// they are returned as `\n`.
pub fn from_lmbcs_text(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for (i, part) in bytes.split(|&b| b == 0).enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(&from_lmbcs(part));
    }
    out
}

/// Encodes text item content: `\r\n` and `\n` line breaks become NUL bytes as Notes stores them.
pub fn to_lmbcs_text(s: &str) -> Vec<u8> {
    let normalized = s.replace("\r\n", "\n");
    let mut out = Vec::with_capacity(normalized.len());
    for (i, line) in normalized.split('\n').enumerate() {
        if i > 0 {
            out.push(0);
        }
        out.extend_from_slice(&to_lmbcs(line));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_round_trip_without_runtime() {
        assert_eq!(to_lmbcs("Form = \"Customer\""), b"Form = \"Customer\"".to_vec());
        assert_eq!(from_lmbcs(b"abc"), "abc");
        assert_eq!(to_lmbcs_z("abc"), b"abc\0".to_vec());
    }

    #[test]
    fn text_line_breaks() {
        assert_eq!(to_lmbcs_text("a\r\nb\nc"), b"a\0b\0c".to_vec());
        assert_eq!(from_lmbcs_text(b"a\0b"), "a\nb");
    }

    #[test]
    fn utf8_chunking_respects_boundaries() {
        let s = "é".repeat(10);
        let chunks = split_chunks(UTF8_TO_LMBCS, s.as_bytes(), 3);
        for c in chunks {
            assert!(std::str::from_utf8(c).is_ok());
        }
    }
}
