//! Editable source of design elements.
//!
//! Two storage paths are used, both verified against real design notes:
//! - Native items, for elements whose source lives in well-defined items: LotusScript
//!   libraries (`$ScriptLib` text), JavaScript / server JavaScript libraries (CDEVENT +
//!   CDBLOBPART in `$JavaScriptLibrary` / `$ServerJavaScriptLibrary`), LotusScript and formula
//!   agents (CDACTION records in `$AssistAction`) and file-based elements (CDFILEHEADER +
//!   CDFILESEGMENT in `$FileData`, plus `$ConfigData` for custom controls).
//! - Designer DXL, for code embedded in forms, views, pages and similar elements: every
//!   `<code event=...>` element becomes a unit addressed by its path in the DXL tree.

use serde::Serialize;

use super::cd::{self, AgentAction};
use super::element::DesignEntry;
use super::DesignType;
use crate::error::{DominoError, ErrorCode, Result};
use crate::lmbcs;
use crate::note::Note;

/// Where a unit is stored and how it is written back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Storage {
    /// `$ScriptLib` text item(s).
    ScriptLib,
    /// `$AssistAction` LotusScript or formula action.
    AgentAction { formula: bool, flags: u32 },
    /// CDEVENT + CDBLOBPART in the named item.
    Event { item: &'static str, flags: u32, event_type: u16, action_type: u16, blob_max: u16, nul: bool },
    /// CDFILEHEADER + CDFILESEGMENT in `data`, with its byte count in `size`.
    File { data: &'static str, size: &'static str, extension: String },
    /// A `<code>` element in Designer DXL.
    Dxl { path: String },
}

impl Storage {
    pub fn describe(&self) -> String {
        match self {
            Storage::ScriptLib => "$ScriptLib".into(),
            Storage::AgentAction { .. } => "$AssistAction".into(),
            Storage::Event { item, .. } => (*item).into(),
            Storage::File { data, .. } => (*data).into(),
            Storage::Dxl { .. } => "dxl".into(),
        }
    }

    pub fn is_dxl(&self) -> bool {
        matches!(self, Storage::Dxl { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    Text(String),
    Binary(Vec<u8>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LineEnding {
    Lf,
    Crlf,
    Mixed,
    None,
}

pub fn line_ending(s: &str) -> LineEnding {
    let crlf = s.matches("\r\n").count();
    let lf = s.matches('\n').count();
    match (crlf, lf) {
        (0, 0) => LineEnding::None,
        (0, _) => LineEnding::Lf,
        (c, l) if c == l => LineEnding::Crlf,
        _ => LineEnding::Mixed,
    }
}

/// Text as presented for editing: CRLF converted to LF when the text consistently uses CRLF.
pub fn to_editable(s: &str) -> String {
    if line_ending(s) == LineEnding::Crlf { s.replace("\r\n", "\n") } else { s.to_string() }
}

/// Restores the original line-ending convention on edited text.
pub fn from_editable(s: &str, original: LineEnding) -> String {
    match original {
        LineEnding::Crlf => s.replace("\r\n", "\n").replace('\n', "\r\n"),
        _ => s.to_string(),
    }
}

#[derive(Debug, Clone)]
pub struct Unit {
    /// Stable id within the element: `source`, `config`, or a DXL path such as
    /// `field[Subject]/code[defaultvalue]`.
    pub id: String,
    pub location: String,
    pub language: String,
    pub storage: Storage,
    pub content: Content,
}

fn file_language(t: DesignType, ext: &str, name: &str) -> &'static str {
    let lower = name.to_ascii_lowercase();
    let e = if ext.is_empty() { lower.rsplit('.').next().unwrap_or("") } else { ext };
    match t {
        DesignType::Xpage | DesignType::CustomControl => "xsp",
        DesignType::XspProperties => "properties",
        DesignType::Stylesheet => "css",
        DesignType::Theme => "xml",
        _ => match e {
            "css" => "css",
            "js" => "javascript",
            "xml" | "xsp" | "xsl" | "xslt" => "xml",
            "html" | "htm" => "html",
            "json" => "json",
            "properties" => "properties",
            "txt" => "text",
            _ => "text",
        },
    }
}

fn is_text(b: &[u8]) -> bool {
    !b.contains(&0) && std::str::from_utf8(b).is_ok()
}

fn item_values(note: &Note, name: &str) -> Vec<Vec<u8>> {
    note.items_named(name).iter().map(|i| i.raw()).collect()
}

/// Units stored in native items (empty when the element keeps its code elsewhere).
pub fn native_units(note: &Note, e: &DesignEntry, limit: usize) -> Result<Vec<Unit>> {
    let mut out = Vec::new();
    match e.design_type {
        DesignType::ScriptLibrary | DesignType::DatabaseScript if note.has_item("$ScriptLib") => {
            let bytes: Vec<u8> = item_values(note, "$ScriptLib").concat();
            if bytes.len() > limit {
                return Err(DominoError::new(ErrorCode::ResponseTooLarge, format!("source of {} bytes exceeds the limit of {limit} bytes", bytes.len())));
            }
            out.push(Unit {
                id: "source".into(),
                location: "LotusScript library source".into(),
                language: "lotusscript".into(),
                storage: Storage::ScriptLib,
                content: Content::Text(lmbcs::from_lmbcs(&bytes)),
            });
        }
        DesignType::JavascriptLibrary | DesignType::ServerJavascriptLibrary => {
            let (item, lang) = if e.design_type == DesignType::JavascriptLibrary {
                ("$JavaScriptLibrary", "javascript")
            } else {
                ("$ServerJavaScriptLibrary", "server_javascript")
            };
            if note.has_item(item) {
                let ev = cd::read_event(&item_values(note, item), limit)?;
                let nul = ev.data.last() == Some(&0);
                let data = if nul { &ev.data[..ev.data.len() - 1] } else { &ev.data[..] };
                out.push(Unit {
                    id: "source".into(),
                    location: format!("{} source", if lang == "javascript" { "JavaScript library" } else { "Server JavaScript library" }),
                    language: lang.into(),
                    storage: Storage::Event { item, flags: ev.flags, event_type: ev.event_type, action_type: ev.action_type, blob_max: ev.blob_max, nul },
                    content: Content::Text(lmbcs::from_lmbcs(data)),
                });
            }
        }
        DesignType::Agent if note.has_item("$AssistAction") => {
            let v = item_values(note, "$AssistAction");
            match cd::read_action(&v[0])? {
                AgentAction::LotusScript { flags, script } => out.push(Unit {
                    id: "source".into(),
                    location: "LotusScript agent source".into(),
                    language: "lotusscript".into(),
                    storage: Storage::AgentAction { formula: false, flags },
                    content: Content::Text(lmbcs::from_lmbcs(&script)),
                }),
                AgentAction::Formula { flags, compiled } => out.push(Unit {
                    id: "source".into(),
                    location: "Formula agent action".into(),
                    language: "formula".into(),
                    storage: Storage::AgentAction { formula: true, flags },
                    content: Content::Text(crate::formula::decompile(&compiled, false)?),
                }),
                AgentAction::Other => {}
            }
        }
        DesignType::Xpage
        | DesignType::CustomControl
        | DesignType::XspProperties
        | DesignType::FileResource
        | DesignType::Stylesheet
        | DesignType::Theme
        | DesignType::JavaResource => {
            for (data_item, size_item, id, loc) in [("$FileData", "$FileSize", "source", "file content"), ("$ConfigData", "$ConfigSize", "config", "custom control configuration (.xsp-config)")] {
                if !note.has_item(data_item) {
                    continue;
                }
                let fc = cd::read_file(&item_values(note, data_item), limit)?;
                let lang = if id == "config" { "xml" } else { file_language(e.design_type, &fc.extension, &e.name) };
                let content = if is_text(&fc.data) { Content::Text(String::from_utf8(fc.data).unwrap()) } else { Content::Binary(fc.data) };
                out.push(Unit {
                    id: id.into(),
                    location: loc.into(),
                    language: if matches!(content, Content::Binary(_)) { "binary".into() } else { lang.into() },
                    storage: Storage::File { data: data_item, size: size_item, extension: fc.extension },
                    content,
                });
            }
        }
        _ => {}
    }
    Ok(out)
}

const CODE_LANGUAGES: &[&str] = &["lotusscript", "formula", "javascript", "simpleaction", "java"];

fn qualifier(n: &roxmltree::Node) -> String {
    let tag = n.tag_name().name();
    if let Some(v) = n.attribute("name").or_else(|| n.attribute("title")).or_else(|| n.attribute("itemname")).filter(|v| !v.is_empty()) {
        return format!("{tag}[{v}]");
    }
    let idx = n
        .parent()
        .map(|p| p.children().filter(|c| c.is_element() && c.tag_name().name() == tag).position(|c| c == *n).unwrap_or(0))
        .unwrap_or(0);
    format!("{tag}[{}]", idx + 1)
}

/// The language element (`<lotusscript>`, `<formula>`, ...) of a `<code>` element.
fn language_child<'a, 'i>(code: &roxmltree::Node<'a, 'i>) -> Option<roxmltree::Node<'a, 'i>> {
    code.children().find(|c| c.is_element() && CODE_LANGUAGES.contains(&c.tag_name().name()))
}

pub(crate) fn code_path(code: &roxmltree::Node) -> String {
    let mut parts = vec![format!("code[{}]", code.attribute("event").unwrap_or("?"))];
    let root = code.document().root_element();
    let mut cur = code.parent();
    while let Some(p) = cur {
        if !p.is_element() || p == root {
            break;
        }
        // Rich text containers add depth without meaning.
        if !matches!(p.tag_name().name(), "richtext" | "body" | "par" | "run" | "table" | "tablerow" | "tablecell") {
            parts.push(qualifier(&p));
        }
        cur = p.parent();
    }
    parts.reverse();
    parts.join("/")
}

/// Units for every `<code>` element of Designer DXL.
pub fn dxl_units(dxl: &str) -> Result<Vec<Unit>> {
    let doc = roxmltree::Document::parse(dxl).map_err(|e| DominoError::new(ErrorCode::InvalidDxl, format!("cannot parse exported DXL: {e}")))?;
    let mut out: Vec<Unit> = Vec::new();
    for code in doc.descendants().filter(|n| n.has_tag_name("code")) {
        let Some(lang_el) = language_child(&code) else { continue };
        let lang = lang_el.tag_name().name();
        let mut path = code_path(&code);
        let base = path.clone();
        let mut n = 2;
        while out.iter().any(|u| u.id == path) {
            path = format!("{base}#{n}");
            n += 1;
        }
        let text: String = lang_el.children().filter(|c| c.is_text()).filter_map(|c| c.text()).collect();
        out.push(Unit {
            location: format!("{} ({})", base.replace('/', " > "), lang),
            language: lang.to_string(),
            storage: Storage::Dxl { path: path.clone() },
            id: path,
            content: Content::Text(text),
        });
    }
    Ok(out)
}

/// Replaces the text of the unit `path` in Designer DXL, preserving everything else.
pub fn splice_dxl(dxl: &str, path: &str, new_text: &str) -> Result<String> {
    let doc = roxmltree::Document::parse(dxl).map_err(|e| DominoError::new(ErrorCode::InvalidDxl, format!("cannot parse exported DXL: {e}")))?;
    let mut seen: Vec<String> = Vec::new();
    for code in doc.descendants().filter(|n| n.has_tag_name("code")) {
        let Some(lang_el) = language_child(&code) else { continue };
        let base = code_path(&code);
        let mut id = base.clone();
        let mut n = 2;
        while seen.contains(&id) {
            id = format!("{base}#{n}");
            n += 1;
        }
        seen.push(id.clone());
        if id != path {
            continue;
        }
        let escaped = crate::dxl::escape(new_text);
        let texts: Vec<_> = lang_el.children().filter(|c| c.is_text()).collect();
        let mut out = dxl.to_string();
        if texts.len() == 1 {
            out.replace_range(texts[0].range(), &escaped);
        } else if lang_el.children().next().is_none() {
            let r = lang_el.range();
            let src = &dxl[r.clone()];
            let tag = lang_el.tag_name().name();
            let start = if let Some(open) = src.strip_suffix("/>") { format!("{open}>") } else { src[..src.find('>').map(|i| i + 1).unwrap_or(src.len())].to_string() };
            out.replace_range(r, &format!("{start}{escaped}</{tag}>"));
        } else {
            return Err(DominoError::unsupported(format!("unit '{path}' contains markup and cannot be replaced as text")));
        }
        return Ok(out);
    }
    Err(DominoError::invalid(format!("source unit '{path}' not found")))
}

/// Writes a native unit into the (open, not yet saved) note.
pub fn write_native(note: &Note, unit: &Unit, content: &Content) -> Result<()> {
    let first_flags = |name: &str, default: u16| note.items_named(name).first().map(|i| i.flags).unwrap_or(default);
    match (&unit.storage, content) {
        (Storage::ScriptLib, Content::Text(t)) => {
            let flags = first_flags("$ScriptLib", 0);
            let bytes = lmbcs::to_lmbcs(t);
            note.delete_items("$ScriptLib")?;
            for chunk in split_lines(&bytes, 32000) {
                note.append_raw("$ScriptLib", flags, domino_sys::TYPE_TEXT as u16, chunk)?;
            }
            Ok(())
        }
        (Storage::AgentAction { formula, flags }, Content::Text(t)) => {
            let item_flags = first_flags("$AssistAction", domino_sys::ITEM_SIGN as u16);
            let action = if *formula {
                let compiled = crate::formula::compile_checked(t)?.bytes();
                AgentAction::Formula { flags: *flags, compiled }
            } else {
                AgentAction::LotusScript { flags: *flags, script: lmbcs::to_lmbcs(t) }
            };
            note.replace_raw("$AssistAction", item_flags, domino_sys::TYPE_ACTION as u16, &cd::write_action(&action)?)
        }
        (Storage::Event { item, flags, event_type, action_type, blob_max, nul }, Content::Text(t)) => {
            let item_flags = first_flags(item, domino_sys::ITEM_SIGN as u16);
            let mut data = lmbcs::to_lmbcs(t);
            if *nul {
                data.push(0);
            }
            let ev = cd::EventScript { flags: *flags, event_type: *event_type, action_type: *action_type, data, blob_max: *blob_max };
            note.delete_items(item)?;
            for v in cd::write_event(&ev) {
                note.append_raw(item, item_flags, domino_sys::TYPE_COMPOSITE as u16, &v)?;
            }
            Ok(())
        }
        (Storage::File { data, size, extension }, c) => {
            let bytes = match c {
                Content::Text(t) => t.as_bytes().to_vec(),
                Content::Binary(b) => b.clone(),
            };
            let item_flags = first_flags(data, domino_sys::ITEM_SIGN as u16);
            note.delete_items(data)?;
            for v in cd::write_file(extension, &bytes) {
                note.append_raw(data, item_flags, domino_sys::TYPE_COMPOSITE as u16, &v)?;
            }
            let size_flags = first_flags(size, domino_sys::ITEM_SUMMARY as u16);
            note.set_value(size, &crate::item::ItemValue::Number { value: bytes.len() as f64 }, size_flags)
        }
        (Storage::Dxl { .. }, _) => Err(DominoError::internal("DXL units are written through the DXL importer")),
        _ => Err(DominoError::invalid(format!("unit '{}' holds text; binary content cannot be written to it", unit.id))),
    }
}

/// Splits bytes into chunks of at most `max` bytes, preferring line boundaries.
fn split_lines(b: &[u8], max: usize) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut rest = b;
    while rest.len() > max {
        let cut = rest[..max].iter().rposition(|&c| c == b'\n').map(|i| i + 1).filter(|&i| i > 0).unwrap_or(max);
        out.push(&rest[..cut]);
        rest = &rest[cut..];
    }
    out.push(rest);
    out
}

// ---------------------------------------------------------------------------------------------
// Edit operations
// ---------------------------------------------------------------------------------------------

/// Replaces `old` by `new`, requiring exactly `expected` occurrences.
pub fn replace_exact(text: &str, old: &str, new: &str, expected: usize) -> Result<String> {
    if old.is_empty() {
        return Err(DominoError::invalid("old_text must not be empty"));
    }
    let found = text.matches(old).count();
    if found != expected {
        return Err(DominoError::new(
            ErrorCode::InvalidParameter,
            format!("old_text occurs {found} time(s), expected {expected}; nothing was changed"),
        )
        .with_details(serde_json::json!({ "matches": found, "expected_matches": expected, "lines": match_lines(text, old) })));
    }
    Ok(text.replace(old, new))
}

fn match_lines(text: &str, needle: &str) -> Vec<usize> {
    text.match_indices(needle).map(|(i, _)| text[..i].matches('\n').count() + 1).take(20).collect()
}

/// Replaces lines `start..=end` (1-based) with `new_text`.
pub fn replace_lines(text: &str, start: usize, end: usize, new_text: &str) -> Result<String> {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    if start == 0 || end < start || end > lines.len() {
        return Err(DominoError::invalid(format!("line range {start}-{end} is outside 1-{}", lines.len())));
    }
    let mut out = String::new();
    for l in &lines[..start - 1] {
        out.push_str(l);
    }
    out.push_str(new_text);
    let trailing_nl = lines[end - 1].ends_with('\n');
    if trailing_nl && !new_text.is_empty() && !new_text.ends_with('\n') {
        out.push('\n');
    }
    for l in &lines[end..] {
        out.push_str(l);
    }
    Ok(out)
}

/// Applies a unified diff. Every hunk's context and removed lines must match exactly, either
/// at the stated position or at exactly one other place.
pub fn apply_patch(text: &str, patch: &str) -> Result<String> {
    type Hunk = (Option<usize>, Vec<String>, Vec<String>);
    let mut lines: Vec<String> = text.split('\n').map(str::to_string).collect();
    let mut hunks: Vec<Hunk> = Vec::new();
    let mut cur: Option<Hunk> = None;
    for l in patch.lines() {
        if l.starts_with("@@") {
            if let Some(h) = cur.take() {
                hunks.push(h);
            }
            // "@@ -12,7 +12,8 @@" gives a position hint; a bare "@@" is located by context.
            let ranges = l.trim_start_matches('@').split("@@").next().unwrap_or("").trim();
            let start = if ranges.is_empty() {
                None
            } else {
                Some(
                    ranges
                        .split_whitespace()
                        .next()
                        .and_then(|s| s.strip_prefix('-'))
                        .and_then(|s| s.split(',').next())
                        .and_then(|s| s.parse::<usize>().ok())
                        .ok_or_else(|| DominoError::invalid(format!("malformed hunk header '{l}'")))?,
                )
            };
            cur = Some((start, Vec::new(), Vec::new()));
        } else if let Some((_, old, new)) = cur.as_mut() {
            if let Some(r) = l.strip_prefix('-') {
                old.push(r.to_string());
            } else if let Some(r) = l.strip_prefix('+') {
                new.push(r.to_string());
            } else if l.starts_with('\\') {
                continue;
            } else {
                let r = l.strip_prefix(' ').unwrap_or(l);
                old.push(r.to_string());
                new.push(r.to_string());
            }
        }
        // Lines before the first hunk (---/+++ headers, diff/index lines) are ignored.
    }
    if let Some(h) = cur.take() {
        hunks.push(h);
    }
    if hunks.is_empty() {
        return Err(DominoError::invalid("patch contains no hunks (each hunk starts with a line beginning '@@')"));
    }
    let mut offset: isize = 0;
    for (i, (start, old, new)) in hunks.iter().enumerate() {
        if old.is_empty() && start.is_none() {
            return Err(DominoError::invalid(format!("hunk {} has neither line numbers nor context lines; it cannot be placed", i + 1)));
        }
        let fits = |at: usize| at + old.len() <= lines.len() && lines[at..at + old.len()] == old[..];
        let want = start.map(|st| ((st as isize - 1) + offset).max(0) as usize);
        let at = match want {
            Some(w) if fits(w) => w,
            _ => {
                let cands: Vec<usize> = (0..=lines.len().saturating_sub(old.len())).filter(|&a| fits(a)).collect();
                match cands.as_slice() {
                    [one] => *one,
                    [] => return Err(DominoError::invalid(format!("hunk {} does not match the current source", i + 1))),
                    _ => return Err(DominoError::invalid(format!("hunk {} matches {} places; add more context", i + 1, cands.len()))),
                }
            }
        };
        lines.splice(at..at + old.len(), new.iter().cloned());
        offset += new.len() as isize - old.len() as isize + want.map(|w| at as isize - w as isize).unwrap_or(0);
    }
    Ok(lines.join("\n"))
}

/// Numbered excerpt of `text` (1-based inclusive range, clamped).
pub fn excerpt(text: &str, start: usize, end: usize) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let s = start.max(1);
    let e = end.min(lines.len());
    let width = e.to_string().len();
    (s..=e).map(|n| format!("{n:>width$}| {}", lines[n - 1])).collect::<Vec<_>>().join("\n")
}

/// Unified diff of two texts for previews.
pub fn unified(old: &str, new: &str, label: &str) -> String {
    similar::TextDiff::from_lines(old, new).unified_diff().context_radius(3).header(&format!("{label} (current)"), &format!("{label} (new)")).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patch_forms() {
        let t = "a\nb\nc\n-- note\nd";
        assert_eq!(apply_patch(t, "@@\n b\n-c\n+C\n").unwrap(), "a\nb\nC\n-- note\nd");
        assert_eq!(apply_patch(t, "--- x\n+++ y\n@@ -3,2 +3,2 @@\n c\n--- note\n+++ note\n").unwrap(), "a\nb\nc\n++ note\nd");
        assert!(apply_patch(t, "@@\n+x\n").is_err());
        assert!(apply_patch("x\nx", "@@\n-x\n+y\n").is_err());
    }

    #[test]
    fn endings() {
        assert_eq!(line_ending("a\r\nb\r\n"), LineEnding::Crlf);
        assert_eq!(line_ending("a\nb"), LineEnding::Lf);
        assert_eq!(line_ending("a\r\nb\n"), LineEnding::Mixed);
        assert_eq!(to_editable("a\r\nb"), "a\nb");
        assert_eq!(to_editable("a\r\nb\n"), "a\r\nb\n");
        assert_eq!(from_editable("a\nb", LineEnding::Crlf), "a\r\nb");
    }

    #[test]
    fn edits() {
        let t = "Sub A\n  Call Save(doc)\nEnd Sub\n";
        assert_eq!(replace_exact(t, "Call Save(doc)", "Call Check(doc)", 1).unwrap(), "Sub A\n  Call Check(doc)\nEnd Sub\n");
        let e = replace_exact(t, "Sub", "X", 1).unwrap_err();
        assert_eq!(e.details.unwrap()["matches"], 2);
        assert_eq!(replace_lines(t, 2, 2, "  Beep").unwrap(), "Sub A\n  Beep\nEnd Sub\n");
        assert!(replace_lines(t, 3, 9, "x").is_err());
        let p = "--- a\n+++ b\n@@ -1,3 +1,3 @@\n Sub A\n-  Call Save(doc)\n+  Call Validate(doc)\n End Sub\n";
        assert_eq!(apply_patch(t, p).unwrap(), "Sub A\n  Call Validate(doc)\nEnd Sub\n");
        // Wrong position but unique context still applies.
        let p2 = "@@ -7,2 +7,2 @@\n-  Call Save(doc)\n+  Call X(doc)\n End Sub\n";
        assert_eq!(apply_patch(t, p2).unwrap(), "Sub A\n  Call X(doc)\nEnd Sub\n");
        assert!(apply_patch(t, "@@ -1,1 +1,1 @@\n-nope\n+x\n").is_err());
        assert_eq!(excerpt(t, 2, 3), "2|   Call Save(doc)\n3| End Sub");
    }

    #[test]
    fn dxl_unit_paths() {
        let dxl = "<form name='F'><code event='queryopen'><lotusscript>Sub Q\nEnd Sub</lotusscript></code><body><richtext><par><field name='Subject'><code event='defaultvalue'><formula>\"x\" &amp; \"y\"</formula></code></field></par></richtext></body><actionbar><action title='Save'><code event='click'><formula/></code></action></actionbar></form>";
        let u = dxl_units(dxl).unwrap();
        let ids: Vec<_> = u.iter().map(|x| x.id.as_str()).collect();
        assert_eq!(ids, vec!["code[queryopen]", "field[Subject]/code[defaultvalue]", "actionbar[1]/action[Save]/code[click]"]);
        assert_eq!(u[1].content, Content::Text("\"x\" & \"y\"".into()));
        let s = splice_dxl(dxl, "field[Subject]/code[defaultvalue]", "@UserName & \"<b>\"").unwrap();
        assert!(s.contains("<formula>@UserName &amp; &quot;&lt;b&gt;&quot;</formula>"));
        let s = splice_dxl(dxl, "actionbar[1]/action[Save]/code[click]", "@Command([FileSave])").unwrap();
        assert!(s.contains("<formula>@Command([FileSave])</formula>"));
        assert_eq!(dxl_units(&s).unwrap()[2].content, Content::Text("@Command([FileSave])".into()));
        assert!(splice_dxl(dxl, "nope", "x").is_err());
    }

    #[test]
    fn line_split() {
        let b = b"aaaa\nbbbb\ncccc\n";
        let parts = split_lines(b, 7);
        assert_eq!(parts, vec![&b"aaaa\n"[..], &b"bbbb\n"[..], &b"cccc\n"[..]]);
        assert_eq!(split_lines(b"abcdefgh", 3).concat(), b"abcdefgh");
    }
}
