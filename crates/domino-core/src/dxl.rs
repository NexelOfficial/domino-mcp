//! RAII wrappers for the native DXL exporter and importer (xml.h).
//!
//! Every importer is configured explicitly: callers state which of design elements, documents,
//! ACL and database properties may be touched, so an import can never pull in unrelated parts
//! of the DXL by default. After an import the native result log and the list of imported
//! NoteIDs are returned so callers can verify what actually happened.

use std::ffi::c_void;

use domino_sys::{self as sys, BOOL, BYTE, DWORD};
use serde::Serialize;

use crate::database::Database;
use crate::error::{DominoError, ErrorCode, Result, check};
use crate::idtable::IdTable;
use crate::memory::MemBlock;
use crate::note::Note;
use crate::runtime::api;

/// What the exporter produces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExportFormat {
    /// Designer-style DXL (`<form>`, `<view>`, `<agent>`, ...) with rich text as DXL markup.
    #[default]
    Dxl,
    /// `<note>` elements with every item; rich text and MIME as base64 `<itemdata>`. This is the
    /// most faithful representation the exporter offers and is used for snapshots.
    Raw,
}

pub struct Exporter {
    handle: sys::DXLEXPORTHANDLE,
    limit: usize,
}

struct WriteCtx {
    out: Vec<u8>,
    limit: usize,
    overflow: bool,
}

unsafe extern "C" fn write_cb(buf: *const BYTE, len: DWORD, action: *mut c_void) {
    // SAFETY: `action` is the WriteCtx passed to the export call, alive for its duration;
    // the exporter hands us `len` readable bytes.
    let ctx = unsafe { &mut *(action as *mut WriteCtx) };
    if ctx.overflow || buf.is_null() {
        return;
    }
    if ctx.out.len() + len as usize > ctx.limit {
        ctx.overflow = true;
        return;
    }
    ctx.out.extend_from_slice(unsafe { std::slice::from_raw_parts(buf, len as usize) });
}

impl Exporter {
    /// Creates an exporter producing UTF-8 DXL without a DOCTYPE. `limit` bounds the output size.
    pub fn new(format: ExportFormat, limit: usize) -> Result<Self> {
        let mut h: sys::DXLEXPORTHANDLE = 0;
        // SAFETY: valid output pointer.
        check(unsafe { api().DXLCreateExporter(&mut h) }, || "DXLCreateExporter".into())?;
        let e = Self { handle: h, limit };
        e.set_int(sys::eDxlExportCharset, sys::eDxlExportUtf8)?;
        e.set_bool(sys::eOutputDOCTYPE, false)?;
        e.set_bool(sys::eOutputXmlDecl, true)?;
        e.set_bool(sys::eExitOnFirstFatalError, true)?;
        if format == ExportFormat::Raw {
            e.set_bool(sys::eForceNoteFormat, true)?;
            e.set_int(sys::eDxlRichtextOption, sys::eRichtextAsItemdata)?;
            e.set_int(sys::eDxlMimeOption, sys::eMimeAsItemdata)?;
        }
        Ok(e)
    }

    fn set_bool(&self, prop: sys::DXL_EXPORT_PROPERTY, v: bool) -> Result<()> {
        let mut b: BOOL = v as BOOL;
        // SAFETY: boolean properties take a pointer to a BOOL.
        check(unsafe { api().DXLSetExporterProperty(self.handle, prop, &mut b as *mut BOOL as *mut c_void) }, || {
            format!("DXLSetExporterProperty({prop})")
        })
    }

    fn set_int(&self, prop: sys::DXL_EXPORT_PROPERTY, v: sys::DxlEnum) -> Result<()> {
        let mut x = v;
        // SAFETY: enum-valued properties take a pointer to the enum value.
        check(unsafe { api().DXLSetExporterProperty(self.handle, prop, &mut x as *mut sys::DxlEnum as *mut c_void) }, || {
            format!("DXLSetExporterProperty({prop})")
        })
    }

    /// The exporter's result log, when it logged an error.
    pub fn error_log(&self) -> Option<String> {
        // SAFETY: owned exporter handle.
        if unsafe { api().DXLExportWasErrorLogged(self.handle) } == 0 {
            return None;
        }
        let mut h: sys::MEMHANDLE = 0;
        // SAFETY: the result log is returned as a MEMHANDLE the caller frees (official samples).
        let st = unsafe { api().DXLGetExporterProperty(self.handle, sys::eDxlExportResultLog, &mut h as *mut _ as *mut c_void) };
        if st != 0 {
            return None;
        }
        // SAFETY: handle returned by the exporter and owned by us from here on.
        unsafe { MemBlock::from_raw(h) }.map(|m| m.to_string_lossy())
    }

    fn run(&self, what: &str, f: impl FnOnce(sys::XML_WRITE_FUNCTION, *mut c_void) -> u16) -> Result<String> {
        let mut ctx = WriteCtx { out: Vec::new(), limit: self.limit, overflow: false };
        let st = f(Some(write_cb), &mut ctx as *mut WriteCtx as *mut c_void);
        if ctx.overflow {
            return Err(DominoError::new(
                ErrorCode::ResponseTooLarge,
                format!("DXL for {what} exceeds the configured limit of {} bytes", self.limit),
            ));
        }
        if st != 0 {
            let mut e = DominoError::native(st, format!("DXL export of {what} failed"));
            if let Some(log) = self.error_log() {
                e = e.with_details(serde_json::json!({ "dxl_log": parse_log(&log) }));
            }
            return Err(e);
        }
        String::from_utf8(ctx.out).map_err(|_| DominoError::internal("DXL exporter produced invalid UTF-8"))
    }

    pub fn export_note(&self, note: &Note) -> Result<String> {
        // SAFETY: valid exporter and note handles; callback context outlives the call.
        self.run("note", |cb, ctx| unsafe { api().DXLExportNote(self.handle, cb, note.handle(), ctx) })
    }

    pub fn export_ids(&self, db: &Database, ids: &IdTable) -> Result<String> {
        // SAFETY: valid exporter, database and ID table handles.
        self.run("notes", |cb, ctx| unsafe { api().DXLExportIDTable(self.handle, cb, db.handle(), ids.handle(), ctx) })
    }

    pub fn export_acl(&self, db: &Database) -> Result<String> {
        // SAFETY: valid exporter and database handles.
        self.run("ACL", |cb, ctx| unsafe { api().DXLExportACL(self.handle, cb, db.handle(), ctx) })
    }
}

impl Drop for Exporter {
    fn drop(&mut self) {
        // SAFETY: owned exporter handle.
        unsafe { api().DXLDeleteExporter(self.handle) };
    }
}

/// How the importer treats one kind of content. Mirrors DXLIMPORTOPTION.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportMode {
    Ignore,
    Create,
    IgnoreElseCreate,
    ReplaceElseIgnore,
    ReplaceElseCreate,
    UpdateElseIgnore,
    UpdateElseCreate,
}

impl ImportMode {
    fn native(self) -> sys::DXLIMPORTOPTION {
        match self {
            ImportMode::Ignore => sys::DXLIMPORTOPTION_IGNORE,
            ImportMode::Create => sys::DXLIMPORTOPTION_CREATE,
            ImportMode::IgnoreElseCreate => sys::DXLIMPORTOPTION_IGNORE_ELSE_CREATE,
            ImportMode::ReplaceElseIgnore => sys::DXLIMPORTOPTION_REPLACE_ELSE_IGNORE,
            ImportMode::ReplaceElseCreate => sys::DXLIMPORTOPTION_REPLACE_ELSE_CREATE,
            ImportMode::UpdateElseIgnore => sys::DXLIMPORTOPTION_UPDATE_ELSE_IGNORE,
            ImportMode::UpdateElseCreate => sys::DXLIMPORTOPTION_UPDATE_ELSE_CREATE,
        }
    }
}

/// Explicit importer configuration. There is deliberately no `Default`: every caller decides
/// for each content kind.
#[derive(Debug, Clone, Copy)]
pub struct ImportOptions {
    pub design: ImportMode,
    pub documents: ImportMode,
    pub acl: ImportMode,
    pub replace_db_properties: bool,
    /// Skip replace/update when the DXL's replica ID differs from the target database.
    pub replica_required: bool,
    /// Compile imported LotusScript (native importer option).
    pub compile_lotusscript: bool,
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct LogEntry {
    /// error, fatalerror or warning.
    pub severity: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ImportResult {
    pub note_ids: Vec<u32>,
    pub log: Vec<LogEntry>,
    pub error_logged: bool,
}

pub struct Importer {
    handle: sys::DXLIMPORTHANDLE,
}

struct ReadCtx<'a> {
    data: &'a [u8],
    pos: usize,
}

unsafe extern "C" fn read_cb(buf: *mut BYTE, len: DWORD, action: *mut c_void) -> DWORD {
    // SAFETY: `action` is the ReadCtx passed to DXLImport; `buf` has room for `len` bytes.
    let ctx = unsafe { &mut *(action as *mut ReadCtx) };
    let n = (len as usize).min(ctx.data.len() - ctx.pos);
    if n > 0 {
        unsafe { std::ptr::copy_nonoverlapping(ctx.data.as_ptr().add(ctx.pos), buf, n) };
        ctx.pos += n;
    }
    n as DWORD
}

impl Importer {
    pub fn new(o: &ImportOptions) -> Result<Self> {
        let mut h: sys::DXLIMPORTHANDLE = 0;
        // SAFETY: valid output pointer.
        check(unsafe { api().DXLCreateImporter(&mut h) }, || "DXLCreateImporter".into())?;
        let i = Self { handle: h };
        i.set_int(sys::iDesignImportOption, o.design.native())?;
        i.set_int(sys::iDocumentsImportOption, o.documents.native())?;
        i.set_int(sys::iACLImportOption, o.acl.native())?;
        i.set_bool(sys::iReplaceDbProperties, o.replace_db_properties)?;
        i.set_bool(sys::iReplicaRequiredForReplaceOrUpdate, o.replica_required)?;
        i.set_bool(sys::iCreateFullTextIndex, false)?;
        i.set_bool(sys::iExitOnFirstFatalError, true)?;
        i.set_bool(sys::iCompileLotusScript, o.compile_lotusscript)?;
        i.set_int(sys::iUnknownTokenLogOption, sys::DXLLOGOPTION_FATALERROR)?;
        Ok(i)
    }

    fn set_bool(&self, prop: sys::DXL_IMPORT_PROPERTY, v: bool) -> Result<()> {
        let mut b: BOOL = v as BOOL;
        // SAFETY: boolean properties take a pointer to a BOOL.
        check(unsafe { api().DXLSetImporterProperty(self.handle, prop, &mut b as *mut BOOL as *mut c_void) }, || {
            format!("DXLSetImporterProperty({prop})")
        })
    }

    fn set_int(&self, prop: sys::DXL_IMPORT_PROPERTY, v: sys::DxlEnum) -> Result<()> {
        let mut x = v;
        // SAFETY: enum-valued properties take a pointer to the enum value.
        check(unsafe { api().DXLSetImporterProperty(self.handle, prop, &mut x as *mut sys::DxlEnum as *mut c_void) }, || {
            format!("DXLSetImporterProperty({prop})")
        })
    }

    fn result_log(&self) -> Vec<LogEntry> {
        let mut h: sys::MEMHANDLE = 0;
        // SAFETY: the result log is returned as a MEMHANDLE the caller frees (official samples).
        let st = unsafe { api().DXLGetImporterProperty(self.handle, sys::iResultLog, &mut h as *mut _ as *mut c_void) };
        if st != 0 {
            return Vec::new();
        }
        // SAFETY: handle returned by the importer and owned by us from here on.
        unsafe { MemBlock::from_raw(h) }.map(|m| parse_log(&m.to_string_lossy())).unwrap_or_default()
    }

    fn imported_ids(&self) -> Vec<u32> {
        let mut h: sys::DHANDLE = 0;
        // SAFETY: returns an ID table owned by the importer (released with it); we only scan it.
        let st = unsafe { api().DXLGetImporterProperty(self.handle, sys::iImportedNoteList, &mut h as *mut _ as *mut c_void) };
        if st != 0 || h == 0 {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut id = 0u32;
        let mut first = 1;
        // SAFETY: valid table handle for the importer's lifetime; read-only scan.
        while unsafe { api().IDScan(h, first, &mut id) } != 0 {
            out.push(id);
            first = 0;
        }
        out
    }

    /// Imports `dxl` into `db`. A non-zero native status becomes an error carrying the log.
    pub fn import(&self, db: &Database, dxl: &[u8]) -> Result<ImportResult> {
        let mut ctx = ReadCtx { data: dxl, pos: 0 };
        // SAFETY: valid importer and database handles; the context outlives the call.
        let st = unsafe { api().DXLImport(self.handle, Some(read_cb), db.handle(), &mut ctx as *mut ReadCtx as *mut c_void) };
        // SAFETY: owned importer handle.
        let error_logged = unsafe { api().DXLImportWasErrorLogged(self.handle) } != 0;
        let log = self.result_log();
        let note_ids = self.imported_ids();
        if st != 0 {
            let mut e = DominoError::native(st, "DXL import failed");
            if e.code == ErrorCode::NativeApiError {
                e = e.with_code(ErrorCode::InvalidDxl);
            }
            if let Some(first) = log.iter().find(|l| l.severity != "warning") {
                e.message = format!("{}: {}", e.message, first.message);
            }
            return Err(e.with_details(serde_json::json!({ "dxl_log": log, "imported_note_ids": note_ids.iter().map(|i| crate::util::note_id_hex(*i)).collect::<Vec<_>>() })));
        }
        Ok(ImportResult { note_ids, log, error_logged })
    }
}

impl Drop for Importer {
    fn drop(&mut self) {
        // SAFETY: owned importer handle.
        unsafe { api().DXLDeleteImporter(self.handle) };
    }
}

/// Parses a DXL importer/exporter result log (`<DXLImporterLog><error line=..>..</error>...`).
/// Unparseable logs are returned as a single entry with the raw text.
pub fn parse_log(text: &str) -> Vec<LogEntry> {
    let text = text.trim_matches(char::from(0)).trim();
    if text.is_empty() {
        return Vec::new();
    }
    let Ok(doc) = roxmltree::Document::parse(text) else {
        return vec![LogEntry { severity: "error".into(), message: text.to_string(), line: None, column: None, source: None }];
    };
    let mut out = Vec::new();
    for n in doc.descendants().filter(|n| n.is_element()) {
        let sev = n.tag_name().name();
        if !matches!(sev, "error" | "fatalerror" | "warning") {
            continue;
        }
        let message: String = n.descendants().filter(|c| c.is_text()).filter_map(|c| c.text()).collect::<String>().trim().to_string();
        out.push(LogEntry {
            severity: sev.to_string(),
            message,
            line: n.attribute("line").and_then(|v| v.parse().ok()),
            column: n.attribute("column").and_then(|v| v.parse().ok()),
            source: n.attribute("source").map(str::to_string),
        });
    }
    if out.is_empty() && !text.contains("DXLImporterLog") && !text.contains("DXLExporterLog") {
        out.push(LogEntry { severity: "error".into(), message: text.to_string(), line: None, column: None, source: None });
    }
    out
}

/// DXL element tags that hold design elements in Designer-style DXL.
const DESIGN_TAGS: &[&str] = &[
    "form", "subform", "page", "frameset", "view", "folder", "navigator", "sharedfield", "sharedcolumn", "outline",
    "agent", "scriptlibrary", "databasescript", "sharedactions", "imageresource", "stylesheetresource", "fileresource",
    "javaresource", "appletresource", "webserviceprovider", "webserviceconsumer", "helpaboutdocument", "helpusingdocument",
    "dataconnection", "xpage", "customcontrol", "theme",
];

/// One top-level element of a DXL stream.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct DxlElement {
    pub tag: String,
    /// design, document, acl, database_property or other.
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unid: Option<String>,
    /// For `<note>` elements: the note class attribute.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note_class: Option<String>,
}

fn invalid_xml(e: roxmltree::Error) -> DominoError {
    DominoError::new(ErrorCode::InvalidDxl, format!("DXL is not well-formed XML: {e}"))
}

fn element_kind(n: &roxmltree::Node) -> &'static str {
    let tag = n.tag_name().name();
    match tag {
        "document" => "document",
        "acl" => "acl",
        "note" => match n.attribute("class") {
            Some("document") | None => "document",
            Some("acl") => "acl",
            Some(_) => "design",
        },
        "databaseinfo" | "launchsettings" | "fulltextsettings" | "databaseicon" | "icon" => "database_property",
        t if DESIGN_TAGS.contains(&t) => "design",
        _ => "other",
    }
}

fn top_level<'a, 'i>(doc: &'a roxmltree::Document<'i>) -> Vec<roxmltree::Node<'a, 'i>> {
    let root = doc.root_element();
    if root.tag_name().name() == "database" {
        root.children().filter(|c| c.is_element()).collect()
    } else {
        vec![root]
    }
}

fn note_title(n: &roxmltree::Node) -> Option<String> {
    let item = n.children().find(|c| c.has_tag_name("item") && c.attribute("name").is_some_and(|v| v.eq_ignore_ascii_case("$TITLE")))?;
    let texts: Vec<String> = item.descendants().filter(|d| d.has_tag_name("text")).map(|t| t.text().unwrap_or_default().to_string()).collect();
    Some(texts.join("|"))
}

/// Lists the top-level elements of a DXL stream (the children of `<database>`, or the root).
pub fn elements(text: &str) -> Result<Vec<DxlElement>> {
    let doc = roxmltree::Document::parse(text).map_err(invalid_xml)?;
    Ok(top_level(&doc)
        .iter()
        .map(|n| DxlElement {
            tag: n.tag_name().name().to_string(),
            kind: element_kind(n).to_string(),
            name: n.attribute("name").map(str::to_string).or_else(|| if n.has_tag_name("note") { note_title(n) } else { None }),
            unid: n.children().find(|c| c.has_tag_name("noteinfo")).and_then(|ni| ni.attribute("unid")).map(str::to_string),
            note_class: n.attribute("class").map(str::to_string),
        })
        .collect())
}

/// For DXL holding exactly one design element: sets the element's UNID (`Some`) so a replace
/// import targets that element, or removes its `<noteinfo>` (`None`) so a create import gets
/// a fresh identity. The rest of the text is preserved byte for byte.
pub fn set_identity(text: &str, unid: Option<&str>) -> Result<String> {
    let doc = roxmltree::Document::parse(text).map_err(invalid_xml)?;
    let tops = top_level(&doc);
    let designs: Vec<_> = tops.iter().filter(|n| element_kind(n) == "design").collect();
    if designs.len() != 1 || tops.len() != 1 {
        return Err(DominoError::new(
            ErrorCode::InvalidDxl,
            format!("expected DXL with exactly one design element, found {} element(s) of which {} design", tops.len(), designs.len()),
        ));
    }
    let el = designs[0];
    let noteinfo = el.children().find(|c| c.has_tag_name("noteinfo"));
    let mut out = text.to_string();
    match (unid, noteinfo) {
        (None, None) => {}
        (None, Some(ni)) => out.replace_range(ni.range(), ""),
        (Some(u), Some(ni)) => match ni.attributes().find(|a| a.name() == "unid") {
            Some(a) => out.replace_range(a.range_value(), u),
            None => {
                // Insert after the element name: `<noteinfo` + ` unid='..'`.
                let at = ni.range().start + "<noteinfo".len();
                out.insert_str(at, &format!(" unid='{u}'"));
            }
        },
        (Some(u), None) => {
            let at = match el.first_child() {
                Some(c) => c.range().start,
                None => return Err(DominoError::new(ErrorCode::InvalidDxl, "design element has no content")),
            };
            out.insert_str(at, &format!("<noteinfo unid='{u}'/>"));
        }
    }
    Ok(out)
}

/// Item names whose values change on every save or signature and carry no design meaning.
const VOLATILE_ITEMS: &[&str] = &["$Revisions", "$UpdatedBy", "$Signature", "$SealData", "$AssistLastRun", "$AssistDocCount", "$AssistRunInfo", "$Fonts_Version"];

/// Removes per-save metadata (noteinfo, updatedby, signatures, replica/note IDs) so two
/// exports of equivalent design compare equal.
pub fn normalize(text: &str) -> String {
    normalize_with(text, false)
}

/// Like [`normalize`]; `ignore_compiled` also drops generated code items (LotusScript object
/// code `*_O`, `$AssistAction_Ex`, XPages `$ClassData*` / `$ClassIndexItem` / `$ClassSize*`).
pub fn normalize_with(text: &str, ignore_compiled: bool) -> String {
    let Ok(doc) = roxmltree::Document::parse(text) else { return text.to_string() };
    let mut cut: Vec<std::ops::Range<usize>> = Vec::new();
    for n in doc.descendants().filter(|n| n.is_element()) {
        let tag = n.tag_name().name();
        let volatile_item = tag == "item"
            && n.attribute("name").is_some_and(|v| {
                VOLATILE_ITEMS.iter().any(|x| x.eq_ignore_ascii_case(v)) || (ignore_compiled && is_compiled_item(v))
            });
        if matches!(tag, "noteinfo" | "updatedby" | "wassignedby" | "revisions") || volatile_item {
            cut.push(n.range());
            continue;
        }
        for a in n.attributes() {
            if matches!(a.name(), "replicaid" | "noteid" | "sequence" | "maintenanceversion" | "lastaccessed") {
                cut.push(a.range());
            }
        }
    }
    cut.sort_by_key(|r| r.start);
    let mut out = String::with_capacity(text.len());
    let mut pos = 0;
    for r in cut {
        if r.start < pos {
            continue; // nested inside an already removed range
        }
        out.push_str(&text[pos..r.start]);
        pos = r.end;
    }
    out.push_str(&text[pos..]);
    let out = sort_raw_items(&out);
    // Drop lines left empty by removals.
    out.lines().filter(|l| !l.trim().is_empty()).map(|l| l.trim_end()).collect::<Vec<_>>().join("\n")
}

fn is_compiled_item(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.ends_with("_o") || n == "$assistaction_ex" || n.starts_with("$classdata") || n.starts_with("$classsize") || n == "$classindexitem"
}

/// In raw `<note>` DXL, item order follows storage order, which changes on every save. Sorts
/// the items by name (stable for duplicates) when the note holds nothing but items.
fn sort_raw_items(text: &str) -> String {
    let Ok(doc) = roxmltree::Document::parse(text) else { return text.to_string() };
    let root = doc.root_element();
    if !root.has_tag_name("note") {
        return text.to_string();
    }
    let kids: Vec<_> = root.children().filter(|c| c.is_element()).collect();
    if kids.is_empty() || kids.iter().any(|k| !k.has_tag_name("item")) {
        return text.to_string();
    }
    let start = kids[0].range().start;
    let end = kids[kids.len() - 1].range().end;
    let mut items: Vec<(String, &str)> = kids.iter().map(|k| (k.attribute("name").unwrap_or_default().to_lowercase(), &text[k.range()])).collect();
    items.sort_by(|a, b| a.0.cmp(&b.0));
    let body = items.iter().map(|(_, t)| *t).collect::<Vec<_>>().join("\n");
    format!("{}{}{}", &text[..start], body, &text[end..])
}

/// Escapes text for XML content and attribute values.
pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_parsing() {
        let log = "<?xml version='1.0'?><DXLImporterLog><error source='Input' line='3' column='7'>Unknown element 'bogus'</error><fatalerror>DXL importer operation failed</fatalerror></DXLImporterLog>";
        let l = parse_log(log);
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].line, Some(3));
        assert_eq!(l[0].column, Some(7));
        assert_eq!(l[0].message, "Unknown element 'bogus'");
        assert_eq!(l[1].severity, "fatalerror");
        assert!(parse_log("<DXLImporterLog></DXLImporterLog>").is_empty());
        assert_eq!(parse_log("plain failure")[0].message, "plain failure");
        assert_eq!(escape("a<b & \"c\""), "a&lt;b &amp; &quot;c&quot;");
    }

    const FORM: &str = "<?xml version='1.0'?>\n<form name='Main|m' replicaid='ABC' version='11.0'>\n<noteinfo noteid='1f2' unid='AAAABBBBCCCCDDDDAAAABBBBCCCCDDDD' sequence='3'>\n<created/></noteinfo>\n<updatedby><name>CN=X</name></updatedby>\n<body/></form>";

    #[test]
    fn dxl_elements() {
        let e = elements(FORM).unwrap();
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].kind, "design");
        assert_eq!(e[0].name.as_deref(), Some("Main|m"));
        assert_eq!(e[0].unid.as_deref(), Some("AAAABBBBCCCCDDDDAAAABBBBCCCCDDDD"));
        let db = "<database><document form='x'/><view name='V'/><acl/><note class='form'><item name='$TITLE'><text>Raw</text></item></note></database>";
        let kinds: Vec<_> = elements(db).unwrap().into_iter().map(|e| (e.kind, e.name)).collect();
        assert_eq!(kinds[0].0, "document");
        assert_eq!(kinds[1].0, "design");
        assert_eq!(kinds[2].0, "acl");
        assert_eq!(kinds[3], ("design".to_string(), Some("Raw".to_string())));
        assert!(elements("<form").is_err());
    }

    #[test]
    fn identity() {
        let u = "11112222333344441111222233334444";
        let s = set_identity(FORM, Some(u)).unwrap();
        assert!(s.contains(&format!("unid='{u}'")) && !s.contains("AAAABBBB"));
        let s = set_identity(FORM, None).unwrap();
        assert!(!s.contains("noteinfo") && s.contains("<body/>"));
        let bare = "<view name='V'><code/></view>";
        assert_eq!(set_identity(bare, Some(u)).unwrap(), format!("<view name='V'><noteinfo unid='{u}'/><code/></view>"));
        assert!(set_identity("<database><view name='a'><x/></view><view name='b'><x/></view></database>", None).is_err());
    }

    #[test]
    fn normalization() {
        let n = normalize(FORM);
        assert!(!n.contains("noteinfo") && !n.contains("updatedby") && !n.contains("replicaid"));
        assert!(n.contains("<form name='Main|m'") && n.contains("<body/>"));
        let raw = "<note class='form'><noteinfo unid='X'/><item name='b'><text>2</text></item>\n<item name='A'><text>1</text></item></note>";
        assert_eq!(normalize(raw), "<note class='form'><item name='A'><text>1</text></item>\n<item name='b'><text>2</text></item></note>");
    }
}
