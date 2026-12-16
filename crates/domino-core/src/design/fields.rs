//! Locating references to a field (item) name in code.
//!
//! Formula references are identifiers outside string literals plus the string arguments of
//! @GetField/@SetField and similar; LotusScript, Java, server-side JavaScript and XSP
//! references are the usual item-access calls and bindings. All of these are syntactic
//! findings: an item name built at run time cannot be found, and some patterns (LotusScript
//! extended syntax `doc.Field(0)`, a formula identifier after a temporary variable of the same
//! name was assigned) may refer to something other than the field.

use regex::Regex;

/// One place in a text that refers to the field.
#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub line: u32,
    pub column: u32,
    /// read, write (FIELD x := / @SetField / ReplaceItemValue / setValue), default
    /// (DEFAULT x :=) or binding (XSP value binding).
    pub access: &'static str,
    /// False when the same syntax may refer to something other than the field.
    pub certain: bool,
}

const FORMULA_KEYWORDS: &[&str] = &["select", "field", "default", "environment", "rem"];

/// Identifiers of a formula outside "..." and {...} strings and [Keyword] lists, with byte
/// offsets. @function names are skipped.
pub fn formula_identifiers(text: &str) -> Vec<(usize, &str)> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let skip_to = |i: &mut usize, close: u8| {
        while *i < b.len() && b[*i] != close {
            *i += 1;
        }
        *i += 1;
    };
    while i < b.len() {
        match b[i] {
            b'"' => {
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    if b[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
                i += 1;
            }
            b'{' => skip_to(&mut i, b'}'),
            b'[' => skip_to(&mut i, b']'),
            b'@' => {
                i += 1;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                    i += 1;
                }
            }
            c if c.is_ascii_alphabetic() || c == b'_' || c == b'$' => {
                let start = i;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || matches!(b[i], b'_' | b'$' | b'.')) {
                    i += 1;
                }
                let id = &text[start..i];
                if !FORMULA_KEYWORDS.contains(&id.to_ascii_lowercase().as_str()) {
                    out.push((start, id));
                }
            }
            c if c >= 0x80 => {
                // Skip the rest of a multi-byte character.
                i += 1;
                while i < b.len() && (b[i] & 0xC0) == 0x80 {
                    i += 1;
                }
            }
            _ => i += 1,
        }
    }
    out
}

fn position(text: &str, offset: usize) -> (u32, u32) {
    let before = &text[..offset];
    let line = before.matches('\n').count() as u32 + 1;
    let col = before.rsplit('\n').next().unwrap_or("").chars().count() as u32 + 1;
    (line, col)
}

fn ends_with_keyword(prefix: &str, kw: &str) -> bool {
    prefix.ends_with(kw) && !prefix[..prefix.len() - kw.len()].chars().next_back().is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '@')
}

fn regex_hits(text: &str, patterns: &[(Regex, &'static str, bool)], out: &mut Vec<Hit>) {
    for (re, access, certain) in patterns {
        for m in re.find_iter(text) {
            let (line, column) = position(text, m.start());
            out.push(Hit { line, column, access, certain: *certain });
        }
    }
}

fn finish(mut v: Vec<Hit>) -> Vec<Hit> {
    v.sort_by_key(|h| (h.line, h.column));
    v.dedup_by(|a, b| a.line == b.line && a.column == b.column);
    v
}

fn re(p: String) -> Regex {
    Regex::new(&p).expect("valid pattern")
}

type Patterns = Vec<(Regex, &'static str, bool)>;

/// Field-reference scanner for one field name, with its patterns compiled once.
pub struct Scanner {
    field: String,
    lower: String,
    formula: Patterns,
    lotusscript: Patterns,
    javascript: Patterns,
}

impl Scanner {
    pub fn new(field: &str) -> Self {
        let f = regex::escape(field);
        Scanner {
            field: field.to_string(),
            lower: field.to_ascii_lowercase(),
            formula: vec![
                (re(format!(r#"(?i)@GetField\s*\(\s*"{f}""#)), "read", true),
                (re(format!(r#"(?i)@GetDocField\s*\([^;\)]*;\s*"{f}""#)), "read", true),
                (re(format!(r#"(?i)@Command\s*\(\s*\[\s*EditGotoField\s*\]\s*;\s*"{f}""#)), "read", true),
                (re(format!(r#"(?i)@SetField\s*\(\s*"{f}""#)), "write", true),
                (re(format!(r#"(?i)@SetDocField\s*\([^;\)]*;\s*"{f}""#)), "write", true),
            ],
            lotusscript: vec![
                (re(format!(r#"(?i)\.(?:GetItemValue|GetItemValueInteger|GetItemValueDouble|GetItemValueDateTimeArray|GetItemValueCustomDataBytes|GetFirstItem|HasItem|FieldGetText|GotoField)\s*\(\s*"{f}""#)), "read", true),
                (re(format!(r#"(?i)\.(?:ReplaceItemValue|ReplaceItemValueCustomDataBytes|AppendItemValue|RemoveItem|FieldSetText|FieldAppendText|FieldClear|CopyItem)\s*\(\s*"{f}""#)), "write", true),
                // Extended syntax: doc.Field(0), doc.Field = ... (the object may not be a document).
                (re(format!(r"(?i)\b[A-Za-z_][A-Za-z0-9_]*\.{f}\s*\(\s*\d+\s*\)")), "read", false),
                (re(format!(r"(?im)^\s*[A-Za-z_][A-Za-z0-9_]*\.{f}\s*=")), "write", false),
            ],
            javascript: vec![
                (re(format!(r#"(?i)\.(?:getItemValue|getItemValueString|getItemValueInteger|getItemValueDouble|getItemValueDateTimeArray|getFirstItem|hasItem|getValue)\s*\(\s*["']{f}["']"#)), "read", true),
                (re(format!(r#"(?i)\.(?:replaceItemValue|appendItemValue|removeItem|setValue)\s*\(\s*["']{f}["']"#)), "write", true),
                (re(format!(r"(?i)[#$]\{{\s*[A-Za-z_][A-Za-z0-9_]*\.{f}\s*\}}")), "binding", true),
            ],
        }
    }

    /// References in `text` written in `language` (formula, lotusscript, java, javascript,
    /// server_javascript or xsp); None for languages that cannot refer to fields.
    pub fn scan(&self, language: &str, text: &str) -> Option<Vec<Hit>> {
        let patterns = match language {
            "formula" => &self.formula,
            "lotusscript" => &self.lotusscript,
            "javascript" | "server_javascript" | "xsp" | "java" => &self.javascript,
            _ => return None,
        };
        if !text.to_ascii_lowercase().contains(&self.lower) {
            return Some(vec![]);
        }
        let mut hits = if language == "formula" { formula_identifier_hits(text, &self.field) } else { vec![] };
        regex_hits(text, patterns, &mut hits);
        Some(finish(hits))
    }
}

/// Identifier references to `field` in formula text (FIELD/DEFAULT assignments and reads).
fn formula_identifier_hits(text: &str, field: &str) -> Vec<Hit> {
    let lower = text.to_ascii_lowercase();
    let mut hits = Vec::new();
    // A temporary variable with the field's name shadows the field after its assignment.
    let mut shadowed_from: Option<usize> = None;
    for (off, id) in formula_identifiers(text) {
        if !id.eq_ignore_ascii_case(field) {
            continue;
        }
        let prefix = lower[..off].trim_end();
        let assigns = lower[off + id.len()..].trim_start().starts_with(":=");
        let access = match (assigns, ends_with_keyword(prefix, "field"), ends_with_keyword(prefix, "default")) {
            (true, true, _) => "write",
            (true, _, true) => "default",
            (true, false, false) => {
                shadowed_from.get_or_insert(off);
                continue;
            }
            _ => "read",
        };
        let (line, column) = position(text, off);
        let certain = shadowed_from.is_none_or(|s| off < s);
        hits.push(Hit { line, column, access, certain });
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    fn in_formula(t: &str, f: &str) -> Vec<Hit> {
        Scanner::new(f).scan("formula", t).unwrap()
    }

    fn in_lotusscript(t: &str, f: &str) -> Vec<Hit> {
        Scanner::new(f).scan("lotusscript", t).unwrap()
    }

    fn in_javascript(t: &str, f: &str) -> Vec<Hit> {
        Scanner::new(f).scan("xsp", t).unwrap()
    }

    fn summary(h: &[Hit]) -> Vec<(u32, u32, &'static str, bool)> {
        h.iter().map(|h| (h.line, h.column, h.access, h.certain)).collect()
    }

    #[test]
    fn formulas() {
        let t = "REM {Subject is ignored here};\nx := \"Subject\";\nFIELD Subject := @Trim(Subject);\n@If(subject = \"\"; @Command([Compose]; \"Subject\"); Subject)";
        assert_eq!(summary(&in_formula(t, "Subject")), vec![(3, 7, "write", true), (3, 24, "read", true), (4, 5, "read", true), (4, 51, "read", true)]);
        assert!(in_formula("SELECT Form = \"Memo\"", "Memo").is_empty());
        assert_eq!(in_formula("SELECT Form = \"Memo\"", "Form").len(), 1);
        // A temporary variable shadows the field after its assignment.
        let t = "a := Subject;\nSubject := \"x\";\nSubject";
        assert_eq!(summary(&in_formula(t, "Subject")), vec![(1, 6, "read", true), (3, 1, "read", false)]);
        let t = "DEFAULT Subject := \"\";\n@SetField(\"Subject\"; 1); @GetDocField(id; \"Subject\"); MySubjectField := 1";
        assert_eq!(summary(&in_formula(t, "Subject")), vec![(1, 9, "default", true), (2, 1, "write", true), (2, 26, "read", true)]);
    }

    #[test]
    fn scripts() {
        let ls = "x = doc.GetItemValue(\"Subject\")(0)\nCall doc.ReplaceItemValue(\"Subject\", \"a\")\ny = doc.Subject(0)\ndoc.Subject = \"b\"\nz = doc.GetItemValue(\"SubjectX\")";
        let h = in_lotusscript(ls, "Subject");
        assert_eq!(h.iter().map(|h| (h.line, h.access, h.certain)).collect::<Vec<_>>(), vec![(1, "read", true), (2, "write", true), (3, "read", false), (4, "write", false)]);
        let js = "<xp:inputText value=\"#{document1.Subject}\"/> var s = doc.getItemValueString('Subject'); doc.replaceItemValue(\"Subject\", s);";
        let h = in_javascript(js, "subject");
        assert_eq!(h.iter().map(|h| h.access).collect::<Vec<_>>(), vec!["binding", "read", "write"]);
        assert!(Scanner::new("x").scan("css", "x").is_none());
    }
}
