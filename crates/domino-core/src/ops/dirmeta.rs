//! Directory metadata of a source tree.
//!
//! Every layout directory holds one `metadata.dxl` with what the element files leave out: the
//! root element of each element's DXL (its attributes: name, alias, flags, ...), its note info
//! (UNID, creation time) and the items that are not part of its content. The element files keep
//! only their content:
//! - Designer DXL (forms, views, ...): `<form>` + the body, code and actions + `</form>`;
//! - raw DXL (icons, images, ...): `<note>` + the items + `</note>`;
//! - sources (libraries, resources): the source itself; LotusScript as Domino Designer shows it,
//!   without the `'++LotusScript Development Environment` markers and the generated `(Forward)`
//!   declarations, which are regenerated on import.
//!
//! Splitting and joining are exact: an element's files and its metadata entry join back into the
//! very bytes the export produced (content hashes are computed over those). Export refuses an
//! element that would not join back exactly.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::LazyLock;

use regex::Regex;
use crate::design::dxledit;
use crate::dxl;
use crate::error::{DominoError, Result};

/// The metadata file of each layout directory.
pub const META_FILE: &str = "metadata.dxl";
const DECL: &str = "<?xml version='1.0' encoding='utf-8'?>\n";
const NS_ATTR: &str = " xmlns='http://www.lotus.com/dxl'";
const LS_MARKER: &str = "'++LotusScript Development Environment:";

// ---------------------------------------------------------------------------------------------
// DXL: split and join
// ---------------------------------------------------------------------------------------------

/// What of an element's DXL goes to the metadata entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Split {
    /// Root attributes, note info and the trailing items (Designer DXL).
    Designer,
    /// Root attributes and note info (raw DXL: the items are the content).
    Head,
    /// Everything (the metadata of a source element).
    Whole,
}

/// Removes the DXL namespace from a root start tag.
fn strip_ns(start_tag: &str) -> Option<String> {
    (start_tag.matches(NS_ATTR).count() == 1).then(|| start_tag.replacen(NS_ATTR, "", 1))
}

static ATTR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"^\s+([\w:.-]+)\s*=\s*('[^']*'|"[^"]*")"#).unwrap());

/// Puts the DXL namespace back where the exporter writes it: after the leading `name` and
/// `alias` attributes (`default` and `class` on `<note>`).
fn add_ns(start_tag: &str) -> String {
    if start_tag.contains("xmlns=") {
        return start_tag.to_string();
    }
    let name_end = start_tag.find(|c: char| c.is_whitespace() || c == '>' || c == '/').unwrap_or(start_tag.len());
    let mut pos = name_end;
    while let Some(c) = ATTR.captures(&start_tag[pos..]) {
        if !matches!(&c[1], "name" | "alias" | "class" | "default") {
            break;
        }
        pos += c[0].len();
    }
    format!("{}{NS_ATTR}{}", &start_tag[..pos], &start_tag[pos..])
}

/// Sets attributes on a start tag (replacing ones of the same name).
fn set_attrs(start_tag: &str, attrs: &[(String, String)]) -> String {
    let mut tag = start_tag.to_string();
    for (k, v) in attrs {
        let value = format!("{k}='{}'", dxl::escape(v));
        let re = Regex::new(&format!(r#"(\s){}\s*=\s*('[^']*'|"[^"]*")"#, regex::escape(k))).unwrap();
        if re.is_match(&tag) {
            tag = re.replace(&tag, |c: &regex::Captures| format!("{}{value}", &c[1])).into_owned();
        } else {
            let at = if tag.ends_with("/>") { tag.len() - 2 } else { tag.len() - 1 };
            tag.insert_str(at, &format!(" {value}"));
        }
    }
    tag
}

/// An element's DXL as (content file, metadata entry). Fails when the two would not join back
/// into exactly the same text.
pub(crate) fn split(canonical: &str, mode: Split) -> Result<(Option<String>, String)> {
    split_exact(canonical, mode).ok_or_else(|| DominoError::internal("the exported DXL cannot be split into a file and a metadata entry that join back exactly"))
}

fn split_exact(canonical: &str, mode: Split) -> Option<(Option<String>, String)> {
    let rest = canonical.strip_prefix(DECL)?;
    let doc = roxmltree::Document::parse(rest).ok()?;
    let root = doc.root_element();
    let range = root.range();
    if range.start != 0 || &rest[range.end..] != "\n" {
        return None;
    }
    let tag = root.tag_name().name();
    let st_end = dxledit::start_tag_end(rest, root);
    if rest[..st_end].ends_with("/>") {
        return None;
    }
    let close = format!("</{tag}>");
    if !rest[..range.end].ends_with(&close) {
        return None;
    }
    let inner_end = range.end - close.len();
    let start = strip_ns(&rest[..st_end])?;
    let elems: Vec<roxmltree::Node> = root.children().filter(|n| n.is_element()).collect();
    let head_end = match elems.first() {
        Some(n) if n.has_tag_name("noteinfo") => n.range().end,
        _ => st_end,
    };
    let (content, shell) = match mode {
        Split::Whole => (None, format!("{start}{}{close}", &rest[st_end..inner_end])),
        Split::Head => (Some(format!("<{tag}>\n{}{close}\n", &rest[head_end..inner_end])), format!("{start}{}{close}", &rest[st_end..head_end])),
        Split::Designer => {
            let mut tail_start = inner_end;
            for n in elems.iter().rev() {
                if !n.has_tag_name("item") || n.range().start < head_end {
                    break;
                }
                tail_start = n.range().start;
            }
            (Some(format!("<{tag}>\n{}{close}\n", &rest[head_end..tail_start])), format!("{start}{}{}{close}", &rest[st_end..head_end], &rest[tail_start..inner_end]))
        }
    };
    (join(content.as_deref(), &shell).ok()? == canonical).then_some((content, shell))
}

/// Joins an element's content file and its metadata entry into its DXL. Attributes on the
/// content's root element override those of the metadata entry.
pub(crate) fn join(content: Option<&str>, shell: &str) -> Result<String> {
    let bad = |what: &str, e: String| DominoError::invalid(format!("{what} is not well-formed XML: {e}"));
    let sdoc = roxmltree::Document::parse(shell).map_err(|e| bad("the metadata entry", e.to_string()))?;
    let sroot = sdoc.root_element();
    let tag = sroot.tag_name().name().to_string();
    let close = format!("</{tag}>");
    let s_st_end = dxledit::start_tag_end(shell, sroot);
    let self_closing = shell[..s_st_end].ends_with("/>");
    let mut start = if self_closing { format!("{}>", shell[..s_st_end - 2].trim_end()) } else { shell[..s_st_end].to_string() };
    let s_inner_end = if self_closing { s_st_end } else { sroot.range().end - close.len() };
    let s_head_end = match sroot.children().find(|n| n.is_element()) {
        Some(n) if n.has_tag_name("noteinfo") => n.range().end,
        _ => s_st_end,
    };
    let (head, tail) = (&shell[s_st_end..s_head_end], &shell[s_head_end..s_inner_end]);
    let body = match content {
        None => String::new(),
        Some(c) => {
            let c = c.trim_start_matches('\u{feff}');
            let cdoc = roxmltree::Document::parse(c).map_err(|e| bad("the file", e.to_string()))?;
            let croot = cdoc.root_element();
            if croot.tag_name().name() != tag {
                return Err(DominoError::invalid(format!("the file's root element is <{}>, its metadata entry's is <{tag}>", croot.tag_name().name())));
            }
            let attrs: Vec<(String, String)> = croot.attributes().filter(|a| a.namespace().is_none() && a.name() != "xmlns").map(|a| (a.name().to_string(), a.value().to_string())).collect();
            if !attrs.is_empty() {
                start = set_attrs(&start, &attrs);
            }
            let c_st_end = dxledit::start_tag_end(c, croot);
            if c[..c_st_end].ends_with("/>") {
                String::new()
            } else {
                let from = if c[c_st_end..].starts_with("\r\n") { c_st_end + 2 } else if c[c_st_end..].starts_with('\n') { c_st_end + 1 } else { c_st_end };
                let to = croot.range().end - close.len();
                c[from.min(to)..to].to_string()
            }
        }
    };
    Ok(format!("{DECL}{}{head}{body}{tail}{close}\n", add_ns(&start)))
}

/// A minimal metadata entry for a new element: its root element with a name.
pub(crate) fn new_shell(tag: &str, name: &str) -> String {
    format!("<{tag} name='{}'></{tag}>", dxl::escape(name))
}

/// Whether a file is a whole DXL document (as Designer or an export writes it), rather than an
/// element file of a source tree.
pub(crate) fn is_whole_dxl(text: &str) -> bool {
    text.trim_start_matches('\u{feff}').trim_start().starts_with("<?xml")
}

// ---------------------------------------------------------------------------------------------
// LotusScript: as Designer shows it
// ---------------------------------------------------------------------------------------------

static PROC: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^\s*(?:(?:public|private|static|friend)\s+)*(sub|function|property\s+(?:get|set))\s+([A-Za-z0-9_$%&!#@]+)").unwrap());
static CLASS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^\s*(?:(?:public|private)\s+)?class\s").unwrap());
static END_CLASS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^\s*end\s+class\b").unwrap());
static REM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^\s*%rem\b").unwrap());
static END_REM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^\s*%end\s*rem\b").unwrap());
static OPTION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^\s*(?:option|use|uselsx)\b").unwrap());
static COMMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^\s*(?:'|rem\s)").unwrap());
static TRAILING_COMMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"'[^"]*$"#).unwrap());

fn is_marker(line: &str) -> bool {
    line.starts_with(LS_MARKER)
}

/// The end of `(Options)`: the Option and Use statements at the top, with the blank lines
/// after them.
fn options_end(lines: &[&str]) -> usize {
    let mut last = None;
    for (i, l) in lines.iter().enumerate() {
        let t = l.trim();
        if t.is_empty() || t.starts_with('\'') {
            continue;
        }
        if OPTION.is_match(l) {
            last = Some(i);
            continue;
        }
        break;
    }
    let mut end = last.map_or(0, |i| i + 1);
    while end < lines.len() && lines[end].trim().is_empty() {
        end += 1;
    }
    end
}

/// Lines of the top-level procedures and of the classes (not in a `%REM` block).
fn proc_starts(lines: &[&str]) -> (Vec<usize>, Vec<usize>) {
    let (mut procs, mut classes) = (Vec::new(), Vec::new());
    let (mut depth, mut rem) = (0usize, false);
    for (i, l) in lines.iter().enumerate() {
        if rem {
            rem = !END_REM.is_match(l);
            continue;
        }
        if REM.is_match(l) {
            rem = true;
        } else if CLASS.is_match(l) {
            if depth == 0 {
                classes.push(i);
            }
            depth += 1;
        } else if END_CLASS.is_match(l) {
            depth = depth.saturating_sub(1);
        } else if depth == 0 && PROC.is_match(l) {
            procs.push(i);
        }
    }
    (procs, classes)
}

/// The forward declaration of the procedure or class whose header starts at line `i`: its
/// header (with continuation lines), without a trailing comment.
fn declaration(lines: &[&str], i: usize) -> String {
    let mut sig = lines[i].to_string();
    let mut k = i;
    while sig.trim_end().ends_with('_') && k + 1 < lines.len() {
        k += 1;
        sig = format!("{sig}\n{}", lines[k]);
    }
    if sig.contains('\'') {
        let stripped = TRAILING_COMMENT.replace(&sig, "");
        if stripped != sig {
            sig = stripped.trim_end().to_string();
        }
    }
    format!("Declare {sig}")
}

/// A procedure's section starts with the comments directly above it.
fn section_start(lines: &[&str], proc_line: usize) -> usize {
    let mut j = proc_line;
    while j > 0 {
        let p = lines[j - 1];
        if COMMENT.is_match(p) {
            j -= 1;
        } else if END_REM.is_match(p) {
            let mut k = j - 1;
            while k > 0 && !REM.is_match(lines[k]) {
                k -= 1;
            }
            j = k;
        } else {
            break;
        }
    }
    j
}

/// (section name, version, kind, offset, flags) of a marker line.
fn marker_fields(line: &str) -> Option<(String, String, String, String, String)> {
    let f: Vec<&str> = line.strip_prefix(LS_MARKER)?.split(':').collect();
    (f.len() == 5).then(|| (f[2].to_string(), f[0].to_string(), f[1].to_string(), f[3].to_string(), f[4].to_string()))
}

/// Removes markers and the `(Forward)` section (LF text).
fn ls_strip(text: &str) -> (String, Vec<String>) {
    let mut view = Vec::new();
    let mut markers = Vec::new();
    let mut forward = false;
    for l in text.split('\n') {
        if is_marker(l) {
            forward = l.contains(":(Forward):");
            markers.push(l.to_string());
        } else if !forward {
            view.push(l);
        }
    }
    (view.join("\n"), markers)
}

/// What LotusScript as Designer shows it needs to get Designer's markers back exactly.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct LsHints {
    /// Marker lines that differ from the defaults.
    pub markers: Vec<String>,
    /// The number of lines of `(Options)`, when it is not the Option and Use statements at the
    /// top with the blank lines after them.
    pub options_lines: Option<usize>,
    /// The stored text lacks the NUL terminator Designer writes.
    pub unterminated: bool,
}

/// Adds Designer's markers and `(Forward)` declarations to LotusScript as Designer shows it.
/// Markers already in the text (pasted from Designer) are replaced.
pub(crate) fn ls_join(view: &str, hints: &LsHints) -> String {
    let view = view.trim_end_matches('\0');
    let crlf = view.contains("\r\n");
    let text = if crlf { view.replace("\r\n", "\n") } else { view.to_string() };
    let text = ls_strip(&text).0;
    let lines: Vec<&str> = text.split('\n').collect();
    let hint: HashMap<String, (String, String, String)> = hints.markers.iter().filter_map(|h| marker_fields(h)).map(|(n, v, k, _, b)| (n, (v, k, b))).collect();
    let marker = |name: &str, kind: &str, offset: usize, flags: &str| match hint.get(name) {
        Some((v, k, b)) => format!("{LS_MARKER}{v}:{k}:{name}:{offset}:{b}"),
        None => format!("{LS_MARKER}2:{kind}:{name}:{offset}:{flags}"),
    };
    let options_end = hints.options_lines.map_or_else(|| options_end(&lines), |n| n.min(lines.len()));
    let (procs, classes) = proc_starts(&lines);
    let starts: Vec<usize> = procs.iter().map(|&i| section_start(&lines, i).max(options_end)).collect();
    let mut declared: Vec<usize> = classes.iter().chain(&procs).copied().collect();
    declared.sort();
    let forward: Vec<String> = declared.iter().map(|&i| declaration(&lines, i)).collect();
    let mut sections = Vec::new();
    for (&start, &i) in starts.iter().zip(&procs) {
        let c = PROC.captures(lines[i]).expect("procedure line");
        let (kind, name) = (c[1].to_ascii_lowercase(), c[2].to_string());
        let code = match kind.as_str() {
            "sub" => "2",
            "function" => "1",
            _ => "3",
        };
        let flags = if name.eq_ignore_ascii_case("initialize") || name.eq_ignore_ascii_case("terminate") { "10" } else { "8" };
        sections.push((start, marker(&name, code, i - start + 1, flags)));
    }
    let mut out: Vec<String> = vec![marker("(Options)", "5", 0, "74")];
    out.extend(lines[..options_end].iter().map(|s| s.to_string()));
    out.push(marker("(Forward)", "5", 0, "1"));
    out.extend(forward);
    out.push(String::new());
    out.push(marker("(Declarations)", "5", 0, "10"));
    let first = starts.first().copied().unwrap_or(lines.len());
    out.extend(lines[options_end..first].iter().map(|s| s.to_string()));
    for (n, (start, m)) in sections.iter().enumerate() {
        let end = sections.get(n + 1).map_or(lines.len(), |s| s.0);
        out.push(m.clone());
        out.extend(lines[*start..end].iter().map(|s| s.to_string()));
    }
    let joined = out.join("\n");
    let joined = if crlf { joined.replace('\n', "\r\n") } else { joined };
    if hints.unterminated { joined } else { joined + "\0" }
}

/// LotusScript as Designer shows it (no markers, no `(Forward)` section) and the hints to get
/// the markers back. Ok(None): the text has no markers (it was not saved by Designer) and is
/// stored as it is. Fails when the parts would not join back exactly.
pub(crate) fn ls_split(canonical: &str) -> Result<Option<(String, LsHints)>> {
    let crlf = canonical.contains("\r\n");
    let body = canonical.strip_suffix('\0').unwrap_or(canonical);
    let text = if crlf { body.replace("\r\n", "\n") } else { body.to_string() };
    if !text.split('\n').any(is_marker) {
        return Ok(None);
    }
    let fail = || DominoError::internal("the LotusScript cannot be split into Designer's view and marker hints that join back exactly");
    if text.contains('\r') {
        return Err(fail());
    }
    let (view, markers) = ls_strip(&text);
    let mut hints = LsHints { unterminated: body.len() == canonical.len(), ..LsHints::default() };
    // (Options) as Designer delimited it, when that is not what the view suggests.
    if text.starts_with(LS_MARKER) && text.split('\n').next().is_some_and(|l| l.contains(":(Options):")) {
        let n = text.split('\n').skip(1).take_while(|l| !is_marker(l)).count();
        if n != options_end(&view.split('\n').collect::<Vec<_>>()) {
            hints.options_lines = Some(n);
        }
    }
    let generated: Vec<String> = ls_join(&view, &hints).split('\n').filter(|l| is_marker(l)).map(str::to_string).collect();
    let by_name: HashMap<String, &String> = generated.iter().filter_map(|g| marker_fields(g).map(|f| (f.0, g))).collect();
    hints.markers = markers.iter().filter(|m| marker_fields(m).is_none_or(|f| by_name.get(&f.0).is_none_or(|g| *g != *m))).cloned().collect();
    let view = if crlf { view.replace('\n', "\r\n") } else { view };
    if ls_join(&view, &hints) != canonical {
        return Err(fail());
    }
    Ok(Some((view, hints)))
}

// ---------------------------------------------------------------------------------------------
// metadata.dxl
// ---------------------------------------------------------------------------------------------

/// One element's metadata entry.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Shell {
    /// The root element of the element's DXL without its content (see [`split`]).
    pub xml: String,
    /// LotusScript source units stored as Designer shows them: unit id → hints.
    pub markers: BTreeMap<String, LsHints>,
}

impl Shell {
    fn is_empty(&self) -> bool {
        self.xml.is_empty() && self.markers.is_empty()
    }
}

/// The entries of one directory's metadata file, by file name (case-insensitively).
#[derive(Debug, Clone, Default)]
pub(crate) struct DirMeta {
    entries: BTreeMap<String, (String, Shell)>,
}

impl DirMeta {
    pub fn get(&self, file: &str) -> Option<&Shell> {
        self.entries.get(&file.to_lowercase()).map(|(_, s)| s)
    }

    pub fn set(&mut self, file: &str, shell: Shell) {
        if shell.is_empty() {
            self.remove(file);
        } else {
            self.entries.insert(file.to_lowercase(), (file.to_string(), shell));
        }
    }

    pub fn remove(&mut self, file: &str) {
        self.entries.remove(&file.to_lowercase());
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn parse(text: &str, what: &str) -> Result<DirMeta> {
        let doc = roxmltree::Document::parse(text).map_err(|e| DominoError::invalid(format!("{what}: not well-formed XML: {e}")))?;
        let mut m = DirMeta::default();
        for el in doc.root_element().children().filter(|n| n.has_tag_name("element")) {
            let file = el.attribute("file").ok_or_else(|| DominoError::invalid(format!("{what}: an <element> has no file attribute")))?;
            let mut shell = Shell::default();
            for c in el.children().filter(|n| n.is_element()) {
                if c.has_tag_name("markers") {
                    let markers = c.text().unwrap_or_default().lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect();
                    let options_lines = c.attribute("optionslines").and_then(|v| v.parse().ok());
                    let unterminated = c.attribute("terminated") == Some("false");
                    shell.markers.insert(c.attribute("unit").unwrap_or("source").to_string(), LsHints { markers, options_lines, unterminated });
                } else if shell.xml.is_empty() {
                    shell.xml = text[c.range()].to_string();
                }
            }
            m.set(file, shell);
        }
        Ok(m)
    }

    pub fn render(&self) -> String {
        let mut out = format!("{DECL}<metadata{NS_ATTR}>\n");
        for (file, shell) in self.entries.values() {
            out.push_str(&format!("<element file='{}'>\n", dxl::escape(file)));
            if !shell.xml.is_empty() {
                out.push_str(&shell.xml);
                out.push('\n');
            }
            for (unit, hints) in &shell.markers {
                out.push_str(&format!("<markers unit='{}'", dxl::escape(unit)));
                if let Some(n) = hints.options_lines {
                    out.push_str(&format!(" optionslines='{n}'"));
                }
                if hints.unterminated {
                    out.push_str(" terminated='false'");
                }
                out.push('>');
                if !hints.markers.is_empty() {
                    out.push('\n');
                    for l in &hints.markers {
                        out.push_str(&dxledit::escape_text(l));
                        out.push('\n');
                    }
                }
                out.push_str("</markers>\n");
            }
            out.push_str("</element>\n");
        }
        out.push_str("</metadata>\n");
        out
    }
}

/// Reads a directory's metadata file (empty when there is none).
pub(crate) fn read_dir_meta(path: &Path) -> Result<DirMeta> {
    match std::fs::read_to_string(path) {
        Ok(t) => DirMeta::parse(&t, &path.display().to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(DirMeta::default()),
        Err(e) => Err(DominoError::invalid(format!("{}: {e}", path.display()))),
    }
}

/// The metadata files of a source tree, read once each.
pub(crate) struct Cache {
    root: PathBuf,
    dirs: RefCell<HashMap<String, Rc<DirMeta>>>,
}

impl Cache {
    pub fn new(root: &Path) -> Cache {
        Cache { root: root.to_path_buf(), dirs: RefCell::new(HashMap::new()) }
    }

    pub fn dir(&self, dir: &str) -> Result<Rc<DirMeta>> {
        if let Some(m) = self.dirs.borrow().get(&dir.to_lowercase()) {
            return Ok(m.clone());
        }
        let m = Rc::new(read_dir_meta(&self.root.join(dir).join(META_FILE))?);
        self.dirs.borrow_mut().insert(dir.to_lowercase(), m.clone());
        Ok(m)
    }

    pub fn shell(&self, dir: &str, file: &str) -> Result<Option<Shell>> {
        Ok(self.dir(dir)?.get(file).cloned())
    }
}

/// (directory, file name) of a tree-relative path.
pub(crate) fn dir_and_name(rel: &str) -> (&str, &str) {
    rel.rsplit_once('/').unwrap_or(("", rel))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FORM: &str = "<?xml version='1.0' encoding='utf-8'?>\n<form name='Main' alias='M' xmlns='http://www.lotus.com/dxl' publicaccess='false'>\n<noteinfo unid='0123456789ABCDEF0123456789ABCDEF'><created><datetime>20240101T000000,00+01</datetime></created></noteinfo><code event='windowtitle'><formula>\"x\"</formula></code>\n<body><richtext>\n<par/></richtext></body>\n<item name='OriginalModTime'><datetime>20240101T000000,00+01</datetime></item>\n<item name='$X'><text>y</text></item></form>\n";

    #[test]
    fn designer_split_round_trips() {
        let (content, shell) = split(FORM, Split::Designer).expect("splits");
        let content = content.unwrap();
        assert!(content.starts_with("<form>\n<code event='windowtitle'>"), "{content}");
        assert!(content.ends_with("</richtext></body>\n</form>\n"), "{content}");
        assert!(!content.contains("noteinfo") && !content.contains("OriginalModTime"));
        assert!(shell.starts_with("<form name='Main' alias='M' publicaccess='false'>\n<noteinfo"), "{shell}");
        assert!(shell.contains("<item name='$X'>") && shell.ends_with("</form>"));
        assert_eq!(join(Some(&content), &shell).unwrap(), FORM);
        // Attributes on the content's root override the entry's.
        let renamed = join(Some(&content.replacen("<form>", "<form name='New'>", 1)), &shell).unwrap();
        assert!(renamed.contains("<form name='New' alias='M' xmlns="), "{renamed}");
    }

    #[test]
    fn head_and_whole() {
        let raw = "<?xml version='1.0' encoding='utf-8'?>\n<note default='true' class='icon' xmlns='http://www.lotus.com/dxl'>\n<noteinfo unid='AB'/>\n<item name='IconBitmap'><rawitemdata type='6'>AAA=</rawitemdata></item></note>\n";
        let (c, s) = split(raw, Split::Head).unwrap();
        assert_eq!(s, "<note default='true' class='icon'>\n<noteinfo unid='AB'/></note>");
        assert!(c.as_deref().unwrap().starts_with("<note>\n\n<item"));
        let (c, s) = split(raw, Split::Whole).unwrap();
        assert!(c.is_none());
        assert_eq!(join(None, &s).unwrap(), raw);
    }

    #[test]
    fn new_elements_join() {
        let dxl = join(Some("<view>\n<column/></view>\n"), &new_shell("view", "All & more")).unwrap();
        assert_eq!(dxl, "<?xml version='1.0' encoding='utf-8'?>\n<view name='All &amp; more' xmlns='http://www.lotus.com/dxl'><column/></view>\n");
        assert!(is_whole_dxl(FORM) && !is_whole_dxl("<view>\n</view>"));
        assert!(join(Some("<form></form>"), "<view name='x'></view>").is_err());
    }

    const LIB: &str = "'++LotusScript Development Environment:2:5:(Options):0:66\nOption Public\nOption Declare\n'++LotusScript Development Environment:2:5:(Forward):0:1\nDeclare Function IsValid(value As String) As Boolean\nDeclare Sub Run \n\n'++LotusScript Development Environment:2:5:(Declarations):0:10\nDim x As Integer\n\n'++LotusScript Development Environment:2:1:IsValid:1:8\nFunction IsValid(value As String) As Boolean ' check\n\tIsValid = True\nEnd Function\n\n'++LotusScript Development Environment:2:2:Run:4:8\n%REM\n\tSub Run\n%END REM\nSub Run \n\tPrint \"x\"\nEnd Sub\n";

    #[test]
    fn lotusscript_round_trips() {
        let (view, hints) = ls_split(LIB).unwrap().expect("has markers");
        assert!(!view.contains("LotusScript Development Environment") && !view.contains("Declare "), "{view}");
        assert!(view.starts_with("Option Public\nOption Declare\nDim x As Integer\n\nFunction IsValid"), "{view}");
        assert_eq!(hints.markers, vec!["'++LotusScript Development Environment:2:5:(Options):0:66".to_string()]);
        assert_eq!(hints.options_lines, None);
        assert!(hints.unterminated);
        // Designer's NUL terminator is not part of the view.
        let (v, h) = ls_split(&format!("{LIB}\0")).unwrap().unwrap();
        assert!(!v.contains('\0') && !h.unterminated);
        assert_eq!(ls_join(&v, &h), format!("{LIB}\0"));
        assert_eq!(ls_join(&view, &hints), LIB);
        // CRLF text round-trips too.
        let crlf = LIB.replace('\n', "\r\n");
        let (v, h) = ls_split(&crlf).unwrap().unwrap();
        assert!(v.contains("\r\n"));
        assert_eq!(ls_join(&v, &h), crlf);
        // Text without markers is stored as it is; pasted markers are regenerated.
        assert!(ls_split("Sub Ping\nEnd Sub\n").unwrap().is_none());
        assert_eq!(ls_join(LIB, &hints), LIB);
        // A new procedure gets a marker and a forward declaration.
        let added = ls_join(&format!("{view}\nSub Extra(a As Integer)\nEnd Sub\n"), &hints);
        assert!(added.contains("Declare Sub Extra(a As Integer)\n") && added.contains(":2:2:Extra:1:8\nSub Extra"), "{added}");
    }

    #[test]
    fn options_blank_lines_kept_in_declarations() {
        // The blank line after the Option statements belongs to (Declarations) here.
        let lib = "'++LotusScript Development Environment:2:5:(Options):0:66\nOption Public\nOption Declare\n'++LotusScript Development Environment:2:5:(Forward):0:1\nDeclare Function F() As Boolean\n\n'++LotusScript Development Environment:2:5:(Declarations):0:2\n\n'++LotusScript Development Environment:2:1:F:1:8\nFunction F() As Boolean\nEnd Function \n";
        let (view, hints) = ls_split(lib).unwrap().unwrap();
        assert_eq!(view, "Option Public\nOption Declare\n\nFunction F() As Boolean\nEnd Function \n");
        assert_eq!(hints.options_lines, Some(2));
        assert_eq!(ls_join(&view, &hints), lib);
    }

    #[test]
    fn classes_are_declared_forward() {
        let lib = "'++LotusScript Development Environment:2:5:(Options):0:74\nOption Public\n\n'++LotusScript Development Environment:2:5:(Forward):0:1\nDeclare Public Class Shape\nDeclare Sub Draw\n\n'++LotusScript Development Environment:2:5:(Declarations):0:10\nPublic Class Shape\n\tSub New\n\tEnd Sub\nEnd Class\n\n'++LotusScript Development Environment:2:2:Draw:1:8\nSub Draw\nEnd Sub\n\0";
        let (view, hints) = ls_split(lib).unwrap().unwrap();
        assert_eq!(view, "Option Public\n\nPublic Class Shape\n\tSub New\n\tEnd Sub\nEnd Class\n\nSub Draw\nEnd Sub\n");
        assert_eq!(hints, LsHints::default());
        assert_eq!(ls_join(&view, &hints), lib);
    }

    #[test]
    fn metadata_file_round_trips() {
        let mut m = DirMeta::default();
        let (_, shell) = split(FORM, Split::Designer).unwrap();
        m.set("Main.dxl", Shell { xml: shell.clone(), markers: BTreeMap::new() });
        let hints = LsHints { markers: vec!["'++LotusScript Development Environment:2:5:(Options):0:66".to_string()], options_lines: Some(2), unterminated: true };
        m.set("Lib.lss", Shell { xml: "<note class='filter'/>".into(), markers: BTreeMap::from([("source".to_string(), hints.clone())]) });
        m.set("Empty.lss", Shell::default());
        let text = m.render();
        let back = DirMeta::parse(&text, "test").unwrap();
        assert_eq!(back.get("main.dxl").unwrap().xml, shell);
        assert_eq!(back.get("Lib.lss").unwrap().markers["source"], hints);
        assert!(back.get("Empty.lss").is_none());
        assert_eq!(back.render(), text);
    }
}
