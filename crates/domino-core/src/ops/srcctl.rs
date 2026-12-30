//! Source control: deterministic export of a database design to a directory of files, and
//! import, diff and preview of such a directory against a database.
//!
//! Layout (modeled on, but not compatible with, the Domino Designer on-disk project format):
//! `manifest.json` plus `design/<type directory>/...`. Each directory has one `metadata.dxl`
//! with the metadata of its elements (root attributes, note info, non-content items; see
//! [`super::dirmeta`]); element files hold only their content. Three representations are used:
//! - `designer_dxl`: forms, views, agents and other elements whose code lives in their design
//!   are one normalized Designer-DXL file (the editable source).
//! - `source_with_metadata`: script libraries, XPages, custom controls, style sheets, file
//!   resources and themes are their source file(s); LotusScript as Designer shows it.
//! - `raw_dxl`: everything else (images, icons, Java libraries, ...) is one raw-note DXL file.
//!
//! Normalization drops what changes without a design change (note info, update history,
//! signatures, compiled object code, agent run data, the Designer build stamp), so unchanged
//! designs export to identical bytes. Nothing touches Git.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::database::Database;
use crate::design::compile::{self, CompileState};
use crate::design::element::{self, DesignEntry, DesignSelector};
use crate::design::snapshot::{Store, sha256_hex};
use crate::design::source::{self, Content, LineEnding, Storage, Unit};
use crate::design::{DesignType, dxledit};
use crate::dxl::{ExportFormat, Exporter, LogEntry};
use crate::error::{DominoError, ErrorCode, Result};
use crate::{Access, Session};

use super::analysis::Unreadable;
use super::dirmeta::{self, Split};
use super::design::{ImportModeArg, import_at_unid, import_design, open_full, repair_import_artifacts, reread};
use super::source::{units, uses_dxl};

pub const FORMAT: &str = "domino-mcp-source";
pub const FORMAT_VERSION: u32 = 1;
const MANIFEST: &str = "manifest.json";
const DESIGN_DIR: &str = "design";
const LAYOUT_NOTE: &str = "the directory layout is modeled on Domino Designer on-disk projects but is not a Designer-compatible project";

fn yes() -> bool {
    true
}

fn io_err(path: &Path, e: std::io::Error) -> DominoError {
    DominoError::new(ErrorCode::InvalidParameter, format!("{}: {e}", path.display()))
}

// ---------------------------------------------------------------------------------------------
// Manifest
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Representation {
    DesignerDxl,
    SourceWithMetadata,
    RawDxl,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct UnitFile {
    /// Source unit id (`source`, `config`).
    pub unit: String,
    pub file: String,
    pub language: String,
    /// text (UTF-8) or binary.
    pub encoding: String,
    /// Line endings of the text in the database; restored on import.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line_ending: Option<LineEnding>,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ManifestEntry {
    pub design_type: DesignType,
    pub name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    pub unid: String,
    pub representation: Representation,
    /// The editable file: the element's source, or the Designer DXL for designer_dxl.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_filename: Option<String>,
    /// The element file of raw_dxl elements (their items).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata_filename: Option<String>,
    /// Source units stored as files (source_with_metadata).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub units: Vec<UnitFile>,
    /// SHA-256 of the element's file contents at export.
    pub content_hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SourceDatabase {
    pub database_path: String,
    pub title: String,
    pub replica_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inherits_template: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Manifest {
    pub format: String,
    pub format_version: u32,
    pub generator: String,
    pub database: SourceDatabase,
    /// Only selective exports were made into this directory, so it does not list the whole
    /// design; database elements it does not list are not reported as only_in_database.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub partial: bool,
    /// The design types this directory holds, when a project layout maps only some of them;
    /// database elements of other types are not reported as only_in_database. Empty: all types.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scope: Vec<DesignType>,
    pub elements: Vec<ManifestEntry>,
}

fn read_manifest(dir: &Path) -> Result<Manifest> {
    read_manifest_at(&dir.join(MANIFEST))
}

pub(crate) fn read_manifest_at(path: &Path) -> Result<Manifest> {
    let path = path.to_path_buf();
    let text = std::fs::read_to_string(&path).map_err(|e| io_err(&path, e))?;
    let m: Manifest = serde_json::from_str(&text).map_err(|e| DominoError::invalid(format!("{}: not a valid manifest: {e}", path.display())))?;
    if m.format != FORMAT {
        return Err(DominoError::invalid(format!("{}: format '{}' is not {FORMAT}", path.display(), m.format)));
    }
    if m.format_version > FORMAT_VERSION {
        return Err(DominoError::unsupported(format!("{}: format version {} is newer than this server supports ({FORMAT_VERSION})", path.display(), m.format_version)));
    }
    Ok(m)
}

/// Which directory (relative to the source root, `/`-separated) holds each design type. Types
/// without a directory are outside the layout: they are neither exported nor compared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    dirs: HashMap<DesignType, String>,
}

impl Layout {
    /// The layout of application_export_source: `design/<Designer-style directory>`.
    pub fn designer() -> Layout {
        Layout::prefixed(DESIGN_DIR)
    }

    /// The Designer-style directories (`Forms`, `Code/Agents`, ...) under `prefix` (may be
    /// empty), for every design type.
    pub fn prefixed(prefix: &str) -> Layout {
        let dirs = DesignType::ALL
            .iter()
            .chain([&DesignType::Other])
            .map(|t| (*t, if prefix.is_empty() { t.export_dir().to_string() } else { format!("{prefix}/{}", t.export_dir()) }))
            .collect();
        Layout { dirs }
    }

    /// A layout from (directory, design types) pairs. Directories must be relative, use `/` or
    /// `\`, and contain no `.` or `..` component; a design type may appear in one directory only.
    pub fn from_dirs<'a>(pairs: impl IntoIterator<Item = (&'a str, &'a [DesignType])>) -> Result<Layout> {
        let mut dirs: HashMap<DesignType, String> = HashMap::new();
        for (dir, types) in pairs {
            let norm = normalize_dir(dir)?;
            for t in types {
                if let Some(prev) = dirs.insert(*t, norm.clone()) {
                    if prev != norm {
                        return Err(DominoError::invalid(format!("design type {t} is mapped to two directories: '{prev}' and '{norm}'")));
                    }
                }
            }
        }
        Ok(Layout { dirs })
    }

    pub fn dir(&self, t: DesignType) -> Option<&str> {
        self.dirs.get(&t).map(String::as_str)
    }

    /// The mapped design types, in [`DesignType::ALL`] order (then `other`).
    pub fn types(&self) -> Vec<DesignType> {
        DesignType::ALL.iter().chain([&DesignType::Other]).filter(|t| self.dirs.contains_key(t)).copied().collect()
    }

    /// True when every design type is mapped.
    pub fn is_complete(&self) -> bool {
        DesignType::ALL.iter().chain([&DesignType::Other]).all(|t| self.dirs.contains_key(t))
    }

    /// Distinct directories with the types each holds, sorted by directory.
    pub fn directories(&self) -> Vec<(String, Vec<DesignType>)> {
        let mut m: BTreeMap<String, Vec<DesignType>> = BTreeMap::new();
        for t in self.types() {
            m.entry(self.dirs[&t].clone()).or_default().push(t);
        }
        m.into_iter().collect()
    }

    pub fn without(mut self, types: &[DesignType]) -> Layout {
        self.dirs.retain(|t, _| !types.contains(t));
        self
    }
}

/// Normalizes a layout directory to a relative `/`-separated path without `.`/`..`.
pub(crate) fn normalize_dir(dir: &str) -> Result<String> {
    let d = dir.replace('\\', "/");
    let d = d.trim_matches('/');
    let parts: Vec<&str> = d.split('/').collect();
    if d.is_empty() || parts.iter().any(|p| p.is_empty() || *p == "." || *p == "..") || Path::new(dir).is_absolute() || dir.contains(':') {
        return Err(DominoError::invalid(format!("layout directory '{dir}' must be a relative path below the source root, without '.' or '..'")));
    }
    Ok(parts.join("/"))
}

/// Joins a manifest-relative path to the root, refusing absolute paths and `..`. A colon is
/// refused everywhere, because it makes a drive path on Windows; `encode_name` never writes one.
pub(crate) fn safe_join(root: &Path, rel: &str) -> Result<PathBuf> {
    let p = Path::new(rel);
    if rel.is_empty() || rel.contains(':') || p.components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err(DominoError::invalid(format!("manifest file name '{rel}' must be a relative path without '..'")));
    }
    Ok(root.join(p))
}

// ---------------------------------------------------------------------------------------------
// File names
// ---------------------------------------------------------------------------------------------

/// Encodes a design name as a file name: characters Windows or POSIX reject (and `%`) become
/// `%XX`, as do trailing dots and spaces; reserved device names get their first character
/// encoded.
pub(crate) fn encode_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' | '%') || (c as u32) < 0x20 {
            let mut buf = [0u8; 4];
            for b in c.encode_utf8(&mut buf).bytes() {
                out.push_str(&format!("%{b:02X}"));
            }
        } else {
            out.push(c);
        }
    }
    while out.ends_with('.') || out.ends_with(' ') {
        let c = out.pop().unwrap();
        out.push_str(&format!("%{:02X}", c as u8));
    }
    if out.is_empty() {
        out.push_str("%20");
    }
    let stem = out.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        let first = out.remove(0);
        out = format!("%{:02X}{out}", first as u8);
    }
    out
}

fn extension_for(e: &DesignEntry, language: &str) -> &'static str {
    if e.design_type == DesignType::Theme {
        return "theme";
    }
    match language {
        "lotusscript" => "lss",
        "javascript" => "js",
        "server_javascript" => "jss",
        "xsp" => "xsp",
        "css" => "css",
        "xml" => "xml",
        "properties" => "properties",
        "html" => "html",
        "json" => "json",
        "java" => "java",
        "formula" => "formula",
        "binary" => "",
        _ => "txt",
    }
}

fn with_extension(base: &str, ext: &str) -> String {
    if ext.is_empty() {
        if base.contains('.') { base.to_string() } else { format!("{base}.bin") }
    } else if base.to_ascii_lowercase().ends_with(&format!(".{ext}")) {
        base.to_string()
    } else {
        format!("{base}.{ext}")
    }
}

fn unit_file_name(e: &DesignEntry, base: &str, u: &Unit) -> String {
    if u.id == "source" {
        return with_extension(base, extension_for(e, &u.language));
    }
    if u.id == "config" {
        return match base.strip_suffix(".xsp") {
            Some(stem) => format!("{stem}.xsp-config"),
            None => format!("{base}.xsp-config"),
        };
    }
    format!("{base}.{}.{}", u.id, extension_for(e, &u.language))
}

/// Assigns each element a unique base name within its layout directory (case-insensitively);
/// later duplicates get `~` and the first 8 UNID characters before the extension.
fn base_names(elements: &[DesignEntry], layout: &Layout) -> Vec<String> {
    let mut used: HashSet<String> = HashSet::new();
    let dir = |e: &DesignEntry| layout.dir(e.design_type).unwrap_or(e.design_type.export_dir()).to_string();
    // No element file may be called metadata.dxl.
    let stem = dirmeta::META_FILE.trim_end_matches(".dxl");
    for e in elements {
        used.insert(format!("{}/{stem}", dir(e)).to_lowercase());
    }
    elements
        .iter()
        .map(|e| {
            let mut base = encode_name(&e.name);
            if !used.insert(format!("{}/{}", dir(e), base).to_lowercase()) {
                let tag = &e.unid[..8.min(e.unid.len())];
                base = match base.rfind('.') {
                    Some(i) if i > 0 => format!("{}~{tag}{}", &base[..i], &base[i..]),
                    _ => format!("{base}~{tag}"),
                };
                used.insert(format!("{}/{}", dir(e), base).to_lowercase());
            }
            base
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Normalization
// ---------------------------------------------------------------------------------------------

/// Elements a database has at most one of (the default note of their class): their identity is
/// their type, not their UNID, which differs between databases.
fn is_singleton(t: DesignType) -> bool {
    matches!(t, DesignType::DatabaseIcon | DesignType::AboutDocument | DesignType::UsingDocument)
}

const VOLATILE_ITEMS: &[&str] = &["$Revisions", "$UpdatedBy", "$Signature", "$DesignerBuild", "$AssistLastRun", "$AssistDocCount", "$AssistRunInfo"];
const VOLATILE_ELEMENTS: &[&str] = &["updatedby", "wassignedby", "designchange", "rundata", "revisions"];

/// Compiled code the importer or compiler regenerates ($ScriptLib_O, $$FormScript_O, ...).
fn is_object_code(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    (n.starts_with('$') && n.ends_with("_o")) || n == "$assistaction_ex"
}

/// Collapses whitespace inside start and end tags (outside attribute values) to single spaces
/// and drops it before `>` and `/>`: the exporter wraps long lines inside tags, so wrap points
/// move whenever the text before them changes length.
fn collapse_tag_whitespace(src: &str) -> String {
    const OPAQUE: [(&str, &str); 4] = [("<!--", "-->"), ("<![CDATA[", "]]>"), ("<?", "?>"), ("<!", ">")];
    let mut out = String::with_capacity(src.len());
    let mut rest = src;
    while let Some(lt) = rest.find('<') {
        out.push_str(&rest[..lt]);
        rest = &rest[lt..];
        // Comments, CDATA, processing instructions and declarations are copied unchanged.
        if let Some((open, close)) = OPAQUE.into_iter().find(|(o, _)| rest.starts_with(o)) {
            let end = rest[open.len()..].find(close).map_or(rest.len(), |n| open.len() + n + close.len());
            out.push_str(&rest[..end]);
            rest = &rest[end..];
            continue;
        }
        let mut quote = None;
        let mut space = false;
        let mut end = rest.len();
        for (i, c) in rest.char_indices() {
            match quote {
                Some(q) => {
                    out.push(c);
                    if c == q {
                        quote = None;
                    }
                }
                None if c.is_ascii_whitespace() => space = true,
                None => {
                    if space && c != '>' && !(c == '/' && rest[i + 1..].starts_with('>')) {
                        out.push(' ');
                    }
                    space = false;
                    if c == '\'' || c == '"' {
                        quote = Some(c);
                    }
                    out.push(c);
                    if c == '>' {
                        end = i + 1;
                        break;
                    }
                }
            }
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// Drops what changes without a design change: root version/replica attributes, note info
/// other than UNID and creation time, update history, signatures, compiled object code, agent
/// run data and the Designer build stamp. Whitespace inside tags is collapsed and trailing
/// newlines of LotusScript events dropped (the importer moves them between events). Without
/// `identity` the note info is dropped entirely (for singletons).
pub fn normalize(dxl: &str, identity: bool) -> Result<String> {
    let doc = dxledit::parse(dxl)?;
    let root = doc.root_element();
    let mut edits = dxledit::Edits::default();
    // Root attributes that differ per replica or per Notes version.
    let tag_end = dxledit::start_tag_end(dxl, root);
    let start_tag = &dxl[root.range().start..tag_end];
    static ATTR: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r#"\s+(?:version|maintenanceversion|replicaid)='[^']*'"#).unwrap());
    let cleaned = ATTR.replace_all(start_tag, "");
    if cleaned != start_tag {
        edits.replace(root.range().start..tag_end, cleaned.into_owned());
    }
    // The exporter puts a newline before each sibling element, so a removed element takes the
    // newline before it.
    let with_newline = |start: usize| if dxl[..start].ends_with('\n') { start - 1 } else { start };
    for c in root.children().filter(|c| c.is_element()) {
        let name = c.tag_name().name();
        let r = c.range();
        let volatile_item = name == "item" && c.attribute("name").is_some_and(|n| VOLATILE_ITEMS.iter().any(|v| v.eq_ignore_ascii_case(n)) || is_object_code(n));
        // Identity-free output (singletons) drops noteinfo entirely.
        if VOLATILE_ELEMENTS.contains(&name) || volatile_item || (name == "noteinfo" && !identity) {
            edits.remove(with_newline(r.start)..r.end);
        } else if name == "noteinfo" {
            let unid = c.attribute("unid").unwrap_or_default();
            let created = c.children().find(|x| x.has_tag_name("created")).map(|x| &dxl[x.range()]).unwrap_or("");
            edits.replace(r.start..r.end, format!("<noteinfo unid='{unid}'>{created}</noteinfo>"));
        }
    }
    let text = collapse_tag_whitespace(&edits.apply(dxl)?);
    static LS_END: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"(?:\r?\n)+</lotusscript>").unwrap());
    // One newline after the root element (the exporter writes one or two).
    Ok(format!("{}\n", LS_END.replace_all(&text, "</lotusscript>").trim_end()))
}

// ---------------------------------------------------------------------------------------------
// Export of one element
// ---------------------------------------------------------------------------------------------

/// The files of one exported element, keyed by role (`dxl`, `metadata`, `source:<unit>`).
pub(crate) struct Exported {
    pub entry: ManifestEntry,
    pub files: Vec<(String, String, Vec<u8>)>,
}

fn files_hash(files: &[(String, Vec<u8>)]) -> String {
    let mut buf = Vec::new();
    for (role, bytes) in files {
        buf.extend_from_slice(role.as_bytes());
        buf.push(0);
        buf.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
        buf.extend_from_slice(bytes);
    }
    sha256_hex(&buf)
}

fn is_file_storage(u: &Unit) -> bool {
    matches!(u.storage, Storage::ScriptLib | Storage::Event { .. } | Storage::File { .. })
}

/// Exports one element into `dir` (relative to the source root) as files named after `base`.
/// The metadata of a source element is named after its directory's metadata file, where
/// [`to_disk`] puts it.
pub(crate) fn export_element(s: &Session, db: &Database, e: &DesignEntry, base: &str, dir: &str) -> Result<Exported> {
    let limit = s.config.max_content_bytes.max(64 << 20);
    let note = open_full(db, e)?;
    let (all_units, designer) = units(s, db, &note, e)?;
    let native: Vec<&Unit> = all_units.iter().filter(|u| is_file_storage(u)).collect();
    let identity = !is_singleton(e.design_type);
    let mut files = Vec::new();
    let mut entry = ManifestEntry {
        design_type: e.design_type,
        name: e.name.clone(),
        aliases: e.aliases.clone(),
        unid: e.unid.clone(),
        representation: Representation::RawDxl,
        source_filename: None,
        metadata_filename: None,
        units: vec![],
        content_hash: String::new(),
    };
    if !native.is_empty() {
        entry.representation = Representation::SourceWithMetadata;
        for u in &native {
            let file = format!("{dir}/{}", unit_file_name(e, base, u));
            let (bytes, encoding, le) = match &u.content {
                Content::Text(t) => (t.as_bytes().to_vec(), "text", Some(source::line_ending(t))),
                Content::Binary(b) => (b.clone(), "binary", None),
            };
            entry.units.push(UnitFile { unit: u.id.clone(), file: file.clone(), language: u.language.clone(), encoding: encoding.into(), line_ending: le });
            files.push((format!("source:{}", u.id), file, bytes));
        }
        // Empty placeholders keep the source items (and their storage parameters) in the
        // metadata; the in-memory note is never saved.
        for u in &native {
            let empty = match u.content {
                Content::Text(_) => Content::Text(String::new()),
                Content::Binary(_) => Content::Binary(Vec::new()),
            };
            source::write_native(&note, u, &empty)?;
        }
        let meta = normalize(&Exporter::new(ExportFormat::Raw, limit)?.export_note(&note)?, identity)?;
        entry.source_filename = Some(entry.units[0].file.clone());
        let file = format!("{dir}/{}", dirmeta::META_FILE);
        files.push(("metadata".into(), file, meta.into_bytes()));
    } else if uses_dxl(e.design_type) {
        // LotusScript agents keep their code natively, so units() does not export them as DXL.
        let d = match designer {
            Some(d) => d,
            None => Exporter::new(ExportFormat::Dxl, limit)?.export_note(&note)?,
        };
        entry.representation = Representation::DesignerDxl;
        let file = format!("{dir}/{base}.dxl");
        entry.source_filename = Some(file.clone());
        files.push(("dxl".into(), file, normalize(&d, identity)?.into_bytes()));
    } else {
        let file = format!("{dir}/{base}.dxl");
        entry.metadata_filename = Some(file.clone());
        let raw = Exporter::new(ExportFormat::Raw, limit)?.export_note(&note)?;
        files.push(("metadata".into(), file, normalize(&raw, identity)?.into_bytes()));
    }
    entry.content_hash = files_hash(&files.iter().map(|(r, _, b)| (r.clone(), b.clone())).collect::<Vec<_>>());
    Ok(Exported { entry, files })
}

/// The file that names an element in its directory's metadata file: its DXL file, or its
/// (first) source file.
pub(crate) fn primary_file(e: &ManifestEntry) -> Option<&str> {
    match e.representation {
        Representation::DesignerDxl => e.source_filename.as_deref(),
        Representation::RawDxl => e.metadata_filename.as_deref(),
        Representation::SourceWithMetadata => e.units.first().map(|u| u.file.as_str()).or(e.source_filename.as_deref()),
    }
}

/// The files an entry names, read from `root` and joined with their metadata entries, keyed by
/// role: what the export produced.
pub(crate) fn read_entry_files(root: &Path, entry: &ManifestEntry, meta: &dirmeta::Cache) -> Result<Vec<(String, String, Vec<u8>)>> {
    read_entry_files_as(root, entry, meta, None)
}

/// [`read_entry_files`] with the metadata entry listed under another file name (`key`: the old
/// name of a renamed file).
pub(crate) fn read_entry_files_as(root: &Path, entry: &ManifestEntry, meta: &dirmeta::Cache, key: Option<&str>) -> Result<Vec<(String, String, Vec<u8>)>> {
    let primary = primary_file(entry).ok_or_else(|| DominoError::invalid(format!("manifest entry '{}' names no file", entry.name)))?;
    let (dir, name) = dirmeta::dir_and_name(primary);
    let shell = meta.shell(dir, key.unwrap_or(name))?;
    let meta_rel = format!("{dir}/{}", dirmeta::META_FILE);
    let xml = || shell.as_ref().map(|s| s.xml.as_str()).filter(|x| !x.is_empty()).ok_or_else(|| DominoError::invalid(format!("{meta_rel} has no entry for {}", key.unwrap_or(name))));
    let read = |rel: &str| -> Result<Vec<u8>> {
        let p = safe_join(root, rel)?;
        std::fs::read(&p).map_err(|e| io_err(&p, e))
    };
    let mut out = Vec::new();
    match entry.representation {
        Representation::DesignerDxl | Representation::RawDxl => {
            let text = text_of(&read(primary)?, primary)?;
            let joined = dirmeta::join(Some(&text), xml()?).map_err(|e| DominoError::invalid(format!("{primary}: {}", e.message)))?;
            let role = if entry.representation == Representation::DesignerDxl { "dxl" } else { "metadata" };
            out.push((role.to_string(), primary.to_string(), joined.into_bytes()));
        }
        Representation::SourceWithMetadata => {
            for u in &entry.units {
                let mut bytes = read(&u.file)?;
                if let Some(hints) = shell.as_ref().and_then(|s| s.markers.get(&u.unit)).filter(|_| u.encoding == "text") {
                    bytes = dirmeta::ls_join(&text_of(&bytes, &u.file)?, hints).into_bytes();
                }
                out.push((format!("source:{}", u.unit), u.file.clone(), bytes));
            }
            out.push(("metadata".into(), meta_rel.clone(), dirmeta::join(None, xml()?)?.into_bytes()));
        }
    }
    Ok(out)
}

/// Files to write: (path relative to the source root, bytes).
pub(crate) type DiskFiles = Vec<(String, Vec<u8>)>;

/// What [`export_into`] writes for an exported element: its files (their content only) and its
/// metadata entry.
pub(crate) fn to_disk(x: &Exported) -> Result<(DiskFiles, dirmeta::Shell)> {
    let mut files = Vec::new();
    let mut shell = dirmeta::Shell::default();
    for (role, rel, bytes) in &x.files {
        let mode = match (x.entry.representation, role.as_str()) {
            (Representation::DesignerDxl, "dxl") => Some(Split::Designer),
            (Representation::RawDxl, "metadata") => Some(Split::Head),
            (Representation::SourceWithMetadata, "metadata") => Some(Split::Whole),
            _ => None,
        };
        if let Some(mode) = mode {
            let (content, xml) = dirmeta::split(&text_of(bytes, rel)?, mode)?;
            shell.xml = xml;
            if let Some(c) = content {
                files.push((rel.clone(), c.into_bytes()));
            }
            continue;
        }
        let unit = role.strip_prefix("source:").and_then(|id| x.entry.units.iter().find(|u| u.unit == id));
        match unit.filter(|u| u.language == "lotusscript" && u.encoding == "text") {
            Some(u) => match dirmeta::ls_split(&text_of(bytes, rel)?)? {
                Some((text, hints)) => {
                    shell.markers.insert(u.unit.clone(), hints);
                    files.push((rel.clone(), text.into_bytes()));
                }
                None => files.push((rel.clone(), bytes.clone())),
            },
            None => files.push((rel.clone(), bytes.clone())),
        }
    }
    Ok((files, shell))
}

pub(crate) fn role_hash(files: &[(String, String, Vec<u8>)]) -> String {
    files_hash(&files.iter().map(|(r, _, b)| (r.clone(), b.clone())).collect::<Vec<_>>())
}

// ---------------------------------------------------------------------------------------------
// application_export_source
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExportSourceArgs {
    pub database_path: String,
    /// Absolute directory to export into (created when missing); manifest.json and design/
    /// are written inside it.
    pub output_dir: String,
    /// Export only these design types.
    #[serde(default)]
    pub design_types: Vec<DesignType>,
    /// Export only these elements.
    #[serde(default)]
    pub elements: Vec<DesignSelector>,
    /// After a full export, delete files that the previous manifest in this directory listed
    /// and that are no longer part of the export (default true). Other files are never touched.
    #[serde(default = "yes")]
    pub prune: bool,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ExportSourceResult {
    pub output_dir: String,
    pub manifest: String,
    /// Elements exported in this run.
    pub exported: usize,
    /// Elements listed in the manifest after this run.
    pub manifest_elements: usize,
    pub by_representation: BTreeMap<String, usize>,
    pub files_written: Vec<String>,
    pub files_unchanged: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub files_removed: Vec<String>,
    /// True when only some elements were exported (the manifest was merged).
    pub selective: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unreadable: Vec<Unreadable>,
    pub notes: Vec<String>,
}

/// Removes a file of the tree, then its directory when that is left empty (never the root).
pub(crate) fn remove_tree_file(root: &Path, rel: &str) -> bool {
    let Ok(path) = safe_join(root, rel) else { return false };
    if !path.is_file() || std::fs::remove_file(&path).is_err() {
        return false;
    }
    let mut dir = path.parent();
    while let Some(d) = dir {
        if d == root || !d.starts_with(root) || std::fs::remove_dir(d).is_err() {
            break;
        }
        dir = d.parent();
    }
    true
}

pub(crate) fn write_if_changed(path: &Path, bytes: &[u8]) -> Result<bool> {
    if std::fs::read(path).is_ok_and(|old| old == bytes) {
        return Ok(false);
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| io_err(parent, e))?;
    }
    std::fs::write(path, bytes).map_err(|e| io_err(path, e))?;
    Ok(true)
}

pub(crate) fn sort_key(e: &DesignEntry) -> (usize, String, String) {
    (DesignType::ALL.iter().position(|t| *t == e.design_type).unwrap_or(usize::MAX), e.name.to_lowercase(), e.unid.clone())
}

fn selection(db: &Database, types: &[DesignType], selectors: &[DesignSelector]) -> Result<Vec<DesignEntry>> {
    let mut v = if selectors.is_empty() { element::enumerate(db, types)? } else { Vec::new() };
    for sel in selectors {
        let e = element::resolve(db, sel)?;
        if (types.is_empty() || types.contains(&e.design_type)) && !v.iter().any(|x: &DesignEntry| x.unid == e.unid) {
            v.push(e);
        }
    }
    Ok(v)
}

/// Base names of the elements in the layout, assigned over the whole (mapped) design in a fixed
/// order so that they do not depend on which elements are exported.
pub(crate) fn layout_bases(db: &Database, layout: &Layout) -> Result<HashMap<String, String>> {
    Ok(bases_of(&element::enumerate(db, &[])?, layout))
}

/// [`layout_bases`] from an enumeration already made.
fn bases_of(design: &[DesignEntry], layout: &Layout) -> HashMap<String, String> {
    let mut all: Vec<DesignEntry> = design.iter().filter(|e| layout.dir(e.design_type).is_some()).cloned().collect();
    all.sort_by_key(sort_key);
    all.iter().map(|e| e.unid.clone()).zip(base_names(&all, layout)).collect()
}

/// Logs the progress of a long loop at most every few seconds (remote databases and large
/// designs take minutes; the CLI shows these lines).
pub(crate) struct Progress {
    what: &'static str,
    total: usize,
    done: usize,
    started: std::time::Instant,
    last: std::time::Instant,
}

impl Progress {
    pub(crate) fn new(what: &'static str, total: usize) -> Progress {
        let now = std::time::Instant::now();
        Progress { what, total, done: 0, started: now, last: now }
    }

    /// Logs the start of a loop worth reporting, so the work shows before the first interval.
    pub(crate) fn start(&self) {
        if self.total > 0 {
            tracing::info!("{}: {} element(s)", self.what, self.total);
        }
    }

    pub(crate) fn tick(&mut self) {
        self.done += 1;
        if self.last.elapsed() >= std::time::Duration::from_secs(5) {
            self.last = std::time::Instant::now();
            let rate = self.done as f64 / self.started.elapsed().as_secs_f64().max(0.001);
            let left = (self.total.saturating_sub(self.done)) as f64 / rate.max(0.001);
            tracing::info!("{}: {} of {} ({:.0}%), about {:.0}s left", self.what, self.done, self.total, 100.0 * self.done as f64 / self.total.max(1) as f64, left);
        }
    }
}

/// Where and how [`export_into`] writes.
pub(crate) struct ExportTarget<'a> {
    pub root: &'a Path,
    pub manifest_path: &'a Path,
    pub layout: &'a Layout,
    pub database_path: &'a str,
    /// Keep the database section of an existing manifest (projects: the manifest is shared
    /// through version control by people syncing with different databases).
    pub keep_database: bool,
    /// The database's whole design, when the caller already enumerated it (current as of the
    /// export): saves a second search over every design note, which takes long on servers.
    pub design: Option<&'a [DesignEntry]>,
}

/// What [`export_into`] exports.
pub(crate) struct ExportRequest {
    pub chosen: Vec<DesignEntry>,
    /// The chosen elements are the whole design in scope: the manifest is rebuilt from them,
    /// rather than merged into the previous one.
    pub full: bool,
    /// Full exports: delete files the previous manifest listed that are no longer exported.
    pub prune: bool,
    /// Manifest entries (UNIDs, upper case) to drop when merging.
    pub drop: HashSet<String>,
    /// Value of the manifest's `partial` flag; None: computed as application_export_source does.
    pub partial: Option<bool>,
}

pub(crate) struct ExportOutcome {
    pub result: ExportSourceResult,
    /// The manifest entries written in this run, by UNID (upper case).
    pub exported: HashMap<String, ManifestEntry>,
}

/// Exports elements into a source tree and writes its manifest. Files are written only when
/// their bytes change; when an element's files moved (renamed element, changed layout), the
/// files the previous manifest listed for it are removed.
pub(crate) fn export_into(s: &Session, db: &Database, t: &ExportTarget, mut req: ExportRequest) -> Result<ExportOutcome> {
    let bases = match t.design {
        Some(d) => bases_of(d, t.layout),
        None => layout_bases(db, t.layout)?,
    };
    req.chosen.retain(|e| t.layout.dir(e.design_type).is_some());
    req.chosen.sort_by_key(sort_key);
    let mut progress = Progress::new("exporting", req.chosen.len());
    progress.start();
    let previous = read_manifest_at(t.manifest_path).ok();
    let mut notes = Vec::new();
    let id = db.identity()?;
    if let Some(p) = &previous {
        if p.database.replica_id != id.replica_id {
            notes.push(format!("the directory held an export of replica {} ({}); it now holds this database's design", p.database.replica_id, p.database.database_path));
        }
    }
    let old: HashMap<String, ManifestEntry> = previous.iter().flat_map(|m| m.elements.iter().map(|e| (e.unid.to_uppercase(), e.clone()))).collect();
    let mut entries: BTreeMap<String, ManifestEntry> =
        if req.full { BTreeMap::new() } else { old.iter().filter(|(u, _)| !req.drop.contains(*u)).map(|(u, e)| (u.clone(), e.clone())).collect() };
    let mut written = Vec::new();
    let mut unchanged = 0;
    let mut unreadable = Vec::new();
    let mut by_rep: BTreeMap<String, usize> = BTreeMap::new();
    let mut exported = HashMap::new();
    let mut removed = Vec::new();
    // Metadata files, by directory: rebuilt by full exports, updated otherwise.
    let mut metas: BTreeMap<String, dirmeta::DirMeta> = BTreeMap::new();
    if req.full {
        for (dir, _) in t.layout.directories() {
            metas.insert(dir, dirmeta::DirMeta::default());
        }
    }
    let meta_of = |metas: &mut BTreeMap<String, dirmeta::DirMeta>, dir: &str| -> Result<()> {
        if !metas.contains_key(dir) {
            metas.insert(dir.to_string(), dirmeta::read_dir_meta(&safe_join(t.root, &format!("{dir}/{}", dirmeta::META_FILE))?)?);
        }
        Ok(())
    };
    let mut set_keys: HashSet<String> = HashSet::new();
    for e in &req.chosen {
        let base = bases.get(&e.unid).cloned().unwrap_or_else(|| encode_name(&e.name));
        let dir = t.layout.dir(e.design_type).unwrap_or_default();
        progress.tick();
        let mut x = match export_element(s, db, e, &base, dir) {
            Ok(x) => x,
            Err(err) => {
                unreadable.push(Unreadable { element: e.into(), code: err.code, message: err.message });
                continue;
            }
        };
        // The previous entry of this element. Singletons (icon, About, Using) are identified by
        // their type: they keep the manifest's UNID, which differs in every database.
        let prev = old.get(&e.unid.to_uppercase()).or_else(|| if is_singleton(e.design_type) { old.values().find(|m| m.design_type == e.design_type) } else { None });
        if let Some(p) = prev.filter(|_| is_singleton(e.design_type)) {
            entries.remove(&p.unid.to_uppercase());
            x.entry.unid = p.unid.clone();
        }
        let (disk, shell) = match to_disk(&x) {
            Ok(d) => d,
            Err(err) => {
                unreadable.push(Unreadable { element: e.into(), code: err.code, message: err.message });
                continue;
            }
        };
        // The metadata entry moves with the element's file.
        if let Some(pf) = prev.and_then(primary_file) {
            if !set_keys.contains(&pf.to_lowercase()) {
                let (d, n) = dirmeta::dir_and_name(pf);
                meta_of(&mut metas, d)?;
                metas.get_mut(d).expect("loaded").remove(n);
            }
        }
        if let Some(pf) = primary_file(&x.entry) {
            let (d, n) = dirmeta::dir_and_name(pf);
            meta_of(&mut metas, d)?;
            metas.get_mut(d).expect("loaded").set(n, shell);
            set_keys.insert(pf.to_lowercase());
        }
        for (rel, bytes) in &disk {
            if write_if_changed(&safe_join(t.root, rel)?, bytes)? {
                written.push(rel.clone());
            } else {
                unchanged += 1;
            }
        }
        // The element's files moved: remove the ones it no longer uses.
        if let Some(prev) = prev {
            let now: HashSet<String> = entry_files(&x.entry).iter().map(|f| f.to_lowercase()).collect();
            for f in entry_files(prev) {
                if !now.contains(&f.to_lowercase()) && remove_tree_file(t.root, &f) {
                    removed.push(f);
                }
            }
        }
        *by_rep.entry(serde_json::to_value(x.entry.representation).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()).or_insert(0) += 1;
        exported.insert(x.entry.unid.to_uppercase(), x.entry.clone());
        entries.insert(x.entry.unid.to_uppercase(), x.entry);
    }
    // Files of the previous manifest no longer referenced (full exports, and dropped entries).
    let keep: HashSet<String> = entries.values().flat_map(entry_files).map(|f| f.to_lowercase()).collect();
    let stale: Vec<&ManifestEntry> = if req.full && req.prune { old.values().collect() } else { req.drop.iter().filter_map(|u| old.get(u)).collect() };
    for pf in stale.iter().filter_map(|e| primary_file(e)) {
        if !keep.contains(&pf.to_lowercase()) && !set_keys.contains(&pf.to_lowercase()) {
            let (d, n) = dirmeta::dir_and_name(pf);
            meta_of(&mut metas, d)?;
            metas.get_mut(d).expect("loaded").remove(n);
        }
    }
    for f in stale.into_iter().flat_map(entry_files) {
        if !keep.contains(&f.to_lowercase()) && !removed.iter().any(|r: &String| r.eq_ignore_ascii_case(&f)) && remove_tree_file(t.root, &f) {
            removed.push(f);
        }
    }
    for (dir, m) in &metas {
        let rel = format!("{dir}/{}", dirmeta::META_FILE);
        if m.is_empty() {
            if safe_join(t.root, &rel)?.is_file() && remove_tree_file(t.root, &rel) {
                removed.push(rel);
            }
        } else if write_if_changed(&safe_join(t.root, &rel)?, m.render().as_bytes())? {
            written.push(rel);
        } else {
            unchanged += 1;
        }
    }
    let mut list: Vec<ManifestEntry> = entries.into_values().collect();
    list.sort_by_key(|m| (DesignType::ALL.iter().position(|t| *t == m.design_type).unwrap_or(usize::MAX), m.name.to_lowercase(), m.unid.clone()));
    let manifest = Manifest {
        format: FORMAT.into(),
        format_version: FORMAT_VERSION,
        generator: format!("domino-mcp {}", env!("CARGO_PKG_VERSION")),
        database: match previous.as_ref().filter(|_| t.keep_database) {
            Some(p) => p.database.clone(),
            None => SourceDatabase { database_path: t.database_path.to_string(), title: id.title, replica_id: id.replica_id, template_name: id.template_name, inherits_template: id.inherits_template },
        },
        partial: req.partial.unwrap_or(!req.full && previous.as_ref().is_none_or(|p| p.partial)),
        scope: if t.layout.is_complete() { vec![] } else { t.layout.types() },
        elements: list,
    };
    let text = serde_json::to_string_pretty(&manifest).map_err(|e| DominoError::internal(e.to_string()))? + "\n";
    let mname = t.manifest_path.strip_prefix(t.root).map(|p| p.display().to_string().replace('\\', "/")).unwrap_or_else(|_| t.manifest_path.display().to_string());
    if write_if_changed(t.manifest_path, text.as_bytes())? {
        written.push(mname);
    } else {
        unchanged += 1;
    }
    if !unreadable.is_empty() {
        notes.push("some elements could not be exported and are not in the manifest (see unreadable)".into());
    }
    let result = ExportSourceResult {
        output_dir: t.root.display().to_string(),
        manifest: t.manifest_path.display().to_string(),
        exported: exported.len(),
        manifest_elements: manifest.elements.len(),
        by_representation: by_rep,
        files_written: written,
        files_unchanged: unchanged,
        files_removed: removed,
        selective: !req.full,
        unreadable,
        notes,
    };
    Ok(ExportOutcome { result, exported })
}

pub fn export_source(s: &mut Session, a: ExportSourceArgs) -> Result<ExportSourceResult> {
    let root = PathBuf::from(&a.output_dir);
    s.config.filesystem.check(&root)?;
    let selective = !a.design_types.is_empty() || !a.elements.is_empty();
    s.with_db(&a.database_path, Access::Read, |s, db| {
        let layout = Layout::designer();
        let mpath = root.join(MANIFEST);
        let chosen = selection(db, &a.design_types, &a.elements)?;
        // No type or element filter: the selection is the whole design.
        let whole = (a.design_types.is_empty() && a.elements.is_empty()).then(|| chosen.clone());
        let target = ExportTarget { root: &root, manifest_path: &mpath, layout: &layout, database_path: &a.database_path, keep_database: false, design: whole.as_deref() };
        let mut out = export_into(s, db, &target, ExportRequest { chosen, full: !selective, prune: a.prune, drop: HashSet::new(), partial: None })?;
        out.result.notes.insert(0, LAYOUT_NOTE.to_string());
        Ok(out.result)
    })
}

pub(crate) fn entry_files(e: &ManifestEntry) -> Vec<String> {
    let mut v: Vec<String> = e.units.iter().map(|u| u.file.clone()).collect();
    v.extend(e.source_filename.iter().cloned());
    v.extend(e.metadata_filename.iter().cloned());
    v.sort();
    v.dedup();
    v
}

// ---------------------------------------------------------------------------------------------
// Comparison of a directory with the database
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ChangeStatus {
    /// Files and database have the same design.
    Unchanged,
    /// Files changed since the export; the database did not.
    ModifiedInFiles,
    /// The database changed since the export; the files did not.
    ModifiedInDatabase,
    /// Both changed, differently.
    Conflict,
    /// In the files only (not in the database).
    OnlyInFiles,
    /// In the database only (not in the manifest).
    OnlyInDatabase,
    /// The manifest lists the element but its files were removed; the database did not change.
    DeletedInFiles,
    /// The element was synced with this database before and is no longer in it; the files did
    /// not change (only reported by project sync, which keeps per-database sync state).
    DeletedInDatabase,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ElementRef {
    pub design_type: DesignType,
    pub name: String,
    pub unid: String,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct FileDiff {
    /// dxl, metadata or source:<unit>.
    pub role: String,
    pub file: String,
    /// Unified diff (database → files) for text; omitted for binary content.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub database_bytes: Option<usize>,
    pub file_bytes: usize,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ElementComparison {
    pub element: ElementRef,
    pub status: ChangeStatus,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<FileDiff>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

pub(crate) struct Compared {
    pub entry: Option<ManifestEntry>,
    pub current: Option<DesignEntry>,
    pub status: ChangeStatus,
    pub files: Vec<(String, String, Vec<u8>)>,
    pub db_files: Vec<(String, String, Vec<u8>)>,
    pub problem: Option<String>,
}

/// The source tree a comparison reads.
pub(crate) struct Tree<'a> {
    pub root: &'a Path,
    pub layout: &'a Layout,
    /// Per-database sync state: the hash each element had when it was last in sync with this
    /// database (UNID upper case). When present it replaces the manifest's content_hash as the
    /// common base, and elements it lists that left the database are deleted_in_database.
    pub state: Option<&'a HashMap<String, String>>,
    /// The database revision of each element when it was last in sync (UNID upper case). An
    /// element whose revision and files are both as they were then is unchanged without being
    /// exported, which keeps comparisons of large or remote designs fast.
    pub revisions: Option<&'a HashMap<String, String>>,
    /// The database's design, when the caller has already enumerated it.
    pub design: Option<&'a [DesignEntry]>,
}

fn entry_selected(m: &ManifestEntry, types: &[DesignType], selectors: &[DesignSelector]) -> bool {
    if !types.is_empty() && !types.contains(&m.design_type) {
        return false;
    }
    selectors.is_empty()
        || selectors.iter().any(|s| {
            s.unid.as_deref().is_some_and(|u| u.eq_ignore_ascii_case(&m.unid))
                || (s.unid.is_none()
                    && s.name.as_deref().is_some_and(|n| m.name.eq_ignore_ascii_case(n) || m.aliases.iter().any(|a| a.eq_ignore_ascii_case(n)))
                    && s.design_type.is_none_or(|t| t == m.design_type))
        })
}

/// Whether every file an entry names is absent (as opposed to unreadable).
pub(crate) fn all_files_missing(root: &Path, m: &ManifestEntry) -> bool {
    entry_files(m).iter().all(|f| safe_join(root, f).is_ok_and(|p| !p.exists()))
}

pub(crate) fn compare(s: &Session, db: &Database, tree: &Tree, manifest: &Manifest, types: &[DesignType], selectors: &[DesignSelector]) -> Result<Vec<Compared>> {
    let mut all = match tree.design {
        Some(d) => d.to_vec(),
        None => element::enumerate(db, &[])?,
    };
    all.sort_by_key(sort_key);
    let bases = bases_of(&all, tree.layout);
    let by_unid: HashMap<String, &DesignEntry> = all.iter().map(|e| (e.unid.to_uppercase(), e)).collect();
    let in_scope = |t: DesignType| (types.is_empty() || types.contains(&t)) && tree.layout.dir(t).is_some() && (manifest.scope.is_empty() || manifest.scope.contains(&t));
    let export_db = |cur: &DesignEntry| {
        let base = bases.get(&cur.unid).cloned().unwrap_or_else(|| encode_name(&cur.name));
        export_element(s, db, cur, &base, tree.layout.dir(cur.design_type).unwrap_or(cur.design_type.export_dir()))
    };
    let cache = dirmeta::Cache::new(tree.root);
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let entries: Vec<&ManifestEntry> = manifest.elements.iter().filter(|m| entry_selected(m, types, selectors) && (in_scope(m.design_type) || !selectors.is_empty())).collect();
    let mut progress = Progress::new("comparing", entries.len());
    for m in entries {
        progress.tick();
        let current = by_unid
            .get(&m.unid.to_uppercase())
            .map(|e| (*e).clone())
            .or_else(|| if is_singleton(m.design_type) { all.iter().find(|e| e.design_type == m.design_type).cloned() } else { None });
        seen.insert(m.unid.to_uppercase());
        if let Some(c) = &current {
            seen.insert(c.unid.to_uppercase());
        }
        let base_hash = tree.state.and_then(|st| st.get(&m.unid.to_uppercase())).unwrap_or(&m.content_hash);
        let files = match read_entry_files(tree.root, m, &cache) {
            Ok(f) => f,
            Err(err) => {
                if all_files_missing(tree.root, m) {
                    // The files were removed: deleted_in_files unless the database changed too.
                    let (status, db_files, problem) = match &current {
                        None => (ChangeStatus::DeletedInFiles, vec![], None),
                        Some(cur) => match export_db(cur) {
                            Ok(x) if role_hash(&x.files) == *base_hash => (ChangeStatus::DeletedInFiles, x.files, None),
                            Ok(x) => (ChangeStatus::Conflict, x.files, Some("the files were removed, but the element changed in the database".to_string())),
                            Err(e) => (ChangeStatus::Conflict, vec![], Some(format!("the files were removed; cannot read the database element: {}", e.message))),
                        },
                    };
                    out.push(Compared { entry: Some(m.clone()), current, status, files: vec![], db_files, problem });
                    continue;
                }
                out.push(Compared { entry: Some(m.clone()), current, status: ChangeStatus::Conflict, files: vec![], db_files: vec![], problem: Some(err.message) });
                continue;
            }
        };
        let Some(cur) = current.clone() else {
            // Synced with this database before, unchanged in the files: deleted in the database.
            let status = match tree.state.and_then(|st| st.get(&m.unid.to_uppercase())) {
                Some(h) if *h == role_hash(&files) => ChangeStatus::DeletedInDatabase,
                _ => ChangeStatus::OnlyInFiles,
            };
            out.push(Compared { entry: Some(m.clone()), current: None, status, files, db_files: vec![], problem: None });
            continue;
        };
        // Unchanged on both sides since the last sync (same revision, same files, files where the
        // layout puts them): no need to export the database element.
        let key = m.unid.to_uppercase();
        let same_revision = tree.revisions.and_then(|r| r.get(&key)).is_some_and(|r| *r == cur.revision);
        let in_place = tree.layout.dir(m.design_type).is_some_and(|d| entry_files(m).iter().all(|f| f.rsplit_once('/').map(|(p, _)| p.eq_ignore_ascii_case(d)).unwrap_or(false)));
        if same_revision && in_place && role_hash(&files) == *base_hash {
            out.push(Compared { entry: Some(m.clone()), current, status: ChangeStatus::Unchanged, db_files: files.clone(), files, problem: None });
            continue;
        }
        let db_files = match export_db(&cur) {
            Ok(x) => x.files,
            Err(err) => {
                out.push(Compared { entry: Some(m.clone()), current, status: ChangeStatus::Conflict, files, db_files: vec![], problem: Some(format!("cannot read the database element: {}", err.message)) });
                continue;
            }
        };
        let (fh, dh) = (role_hash(&files), role_hash(&db_files));
        let status = if fh == dh {
            ChangeStatus::Unchanged
        } else if dh == *base_hash {
            ChangeStatus::ModifiedInFiles
        } else if fh == *base_hash {
            ChangeStatus::ModifiedInDatabase
        } else {
            ChangeStatus::Conflict
        };
        out.push(Compared { entry: Some(m.clone()), current, status, files, db_files, problem: None });
    }
    // Database elements the manifest does not list, within the same scope.
    if selectors.is_empty() && !manifest.partial {
        for e in all.iter().filter(|e| in_scope(e.design_type) && !seen.contains(&e.unid.to_uppercase())) {
            out.push(Compared { entry: None, current: Some(e.clone()), status: ChangeStatus::OnlyInDatabase, files: vec![], db_files: vec![], problem: None });
        }
    }
    Ok(out)
}

pub(crate) fn status_name(s: ChangeStatus) -> String {
    serde_json::to_value(s).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
}

pub(crate) fn element_ref(c: &Compared) -> ElementRef {
    match (&c.entry, &c.current) {
        (Some(m), _) => ElementRef { design_type: m.design_type, name: m.name.clone(), unid: m.unid.clone() },
        (None, Some(e)) => ElementRef { design_type: e.design_type, name: e.name.clone(), unid: e.unid.clone() },
        _ => unreachable!(),
    }
}

pub(crate) fn file_diffs(c: &Compared, max_bytes: usize) -> Vec<FileDiff> {
    let mut out = Vec::new();
    for (role, file, bytes) in &c.files {
        let old = c.db_files.iter().find(|(r, ..)| r == role).map(|(_, _, b)| b);
        if old.is_some_and(|o| o == bytes) {
            continue;
        }
        let diff = match (old.map(|o| std::str::from_utf8(o)), std::str::from_utf8(bytes)) {
            (Some(Ok(o)), Ok(n)) => {
                let mut d = source::unified(o, n, file);
                if d.len() > max_bytes {
                    let mut cut = max_bytes;
                    while !d.is_char_boundary(cut) {
                        cut -= 1;
                    }
                    d.truncate(cut);
                    d.push_str("\n… (diff truncated)\n");
                }
                Some(d)
            }
            (None, Ok(n)) => Some(source::unified("", n, file)),
            _ => None,
        };
        out.push(FileDiff { role: role.clone(), file: file.clone(), diff, database_bytes: old.map(|o| o.len()), file_bytes: bytes.len() });
    }
    out
}

// ---------------------------------------------------------------------------------------------
// application_diff
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DiffSourceArgs {
    pub database_path: String,
    /// Absolute directory holding manifest.json (from application_export_source).
    pub input_dir: String,
    #[serde(default)]
    pub design_types: Vec<DesignType>,
    #[serde(default)]
    pub elements: Vec<DesignSelector>,
    /// Include unified diffs of changed text files (default true).
    #[serde(default = "yes")]
    pub include_diffs: bool,
    /// Report unchanged elements too (default false).
    #[serde(default)]
    pub include_unchanged: bool,
    /// Maximum diff size per file in bytes (default 65536).
    pub max_diff_bytes: Option<usize>,
    /// Maximum elements listed (default 200, at most 5000); the summary counts all.
    pub max_results: Option<usize>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct DiffSourceResult {
    /// Element counts per status.
    pub summary: BTreeMap<String, usize>,
    pub elements: Vec<ElementComparison>,
    /// More elements matched than max_results.
    pub truncated: bool,
    pub notes: Vec<String>,
}

pub fn diff_source(s: &mut Session, a: DiffSourceArgs) -> Result<DiffSourceResult> {
    let root = PathBuf::from(&a.input_dir);
    s.config.filesystem.check(&root)?;
    let manifest = read_manifest(&root)?;
    let max = a.max_diff_bytes.unwrap_or(65536).clamp(1024, 1 << 22);
    let max_results = a.max_results.unwrap_or(200).clamp(1, 5000);
    s.with_db(&a.database_path, Access::Read, |s, db| {
        let layout = Layout::designer();
        let compared = compare(s, db, &Tree { root: &root, layout: &layout, state: None, revisions: None, design: None }, &manifest, &a.design_types, &a.elements)?;
        let mut summary = BTreeMap::new();
        let mut elements = Vec::new();
        let mut truncated = false;
        for c in &compared {
            *summary.entry(status_name(c.status)).or_insert(0) += 1;
            if c.status == ChangeStatus::Unchanged && !a.include_unchanged {
                continue;
            }
            if elements.len() == max_results {
                truncated = true;
                continue;
            }
            let files = if a.include_diffs && c.status != ChangeStatus::Unchanged { file_diffs(c, max) } else { vec![] };
            elements.push(ElementComparison { element: element_ref(c), status: c.status, files, problem: c.problem.clone() });
        }
        let mut notes = vec!["diffs run from the database (old) to the files (new); statuses compare both with the content hashes recorded at export".to_string()];
        if manifest.partial {
            notes.push("the directory holds only selective exports: database elements it does not list are not reported".into());
        }
        Ok(DiffSourceResult { summary, elements, truncated, notes })
    })
}

// ---------------------------------------------------------------------------------------------
// application_import_source / application_import_preview
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImportSourceArgs {
    pub database_path: String,
    /// Absolute directory holding manifest.json (from application_export_source).
    pub input_dir: String,
    /// Import only these design types.
    #[serde(default)]
    pub design_types: Vec<DesignType>,
    /// Import only these elements (matched against the manifest by unid, or name/alias and
    /// design_type).
    #[serde(default)]
    pub elements: Vec<DesignSelector>,
    /// Report what would happen without writing (default false).
    #[serde(default)]
    pub dry_run: bool,
    /// Also import elements that changed in the database since the export (modified_in_database
    /// and conflict), overwriting those database changes (default false).
    #[serde(default)]
    pub force: bool,
    /// Compile imported LotusScript (default true).
    #[serde(default = "yes")]
    pub compile_lotusscript: bool,
    /// Snapshot elements before replacing them (default: snapshots.enabled).
    pub snapshot: Option<bool>,
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PreviewArgs {
    pub database_path: String,
    pub input_dir: String,
    #[serde(default)]
    pub design_types: Vec<DesignType>,
    #[serde(default)]
    pub elements: Vec<DesignSelector>,
    /// Report what force=true would import as well.
    #[serde(default)]
    pub force: bool,
    /// Include unified diffs of the changes an import would make (default false).
    #[serde(default)]
    pub include_diffs: bool,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ImportAction {
    pub element: ElementRef,
    pub status: ChangeStatus,
    /// create, update, skip or none.
    pub action: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Outcome when not a dry run: created, updated, failed, not_attempted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
    /// The database revision after the import.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    /// The element re-exported after the import matches the files.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verified: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compilation: Option<CompileState>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub messages: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<FileDiff>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot_id: Option<String>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ImportSourceResult {
    pub dry_run: bool,
    /// Element counts per outcome (or planned action in a dry run).
    pub summary: BTreeMap<String, usize>,
    /// Element counts per comparison status.
    pub by_status: BTreeMap<String, usize>,
    /// Elements to create, update or skip; elements needing nothing (unchanged, or only in the
    /// database) are only counted.
    pub actions: Vec<ImportAction>,
    /// Problems found in the files before importing (preview only).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub validation: Vec<String>,
    pub warnings: Vec<String>,
}

fn decide(status: ChangeStatus, force: bool) -> (&'static str, Option<String>) {
    match status {
        ChangeStatus::OnlyInFiles => ("create", None),
        ChangeStatus::ModifiedInFiles => ("update", None),
        ChangeStatus::ModifiedInDatabase if force => ("update", Some("force: overwrites changes made in the database since the export".into())),
        ChangeStatus::ModifiedInDatabase => ("skip", Some("changed in the database since the export and not in the files; pass force to overwrite".into())),
        ChangeStatus::Conflict if force => ("update", Some("force: overwrites a conflicting database change".into())),
        ChangeStatus::Conflict => ("skip", Some("changed both in the database and in the files; pass force to import the files".into())),
        ChangeStatus::Unchanged => ("none", None),
        ChangeStatus::OnlyInDatabase => ("none", Some("not in the export; import never deletes design elements".into())),
        ChangeStatus::DeletedInFiles => ("none", Some("the files were removed; import never deletes design elements".into())),
        ChangeStatus::DeletedInDatabase => ("none", Some("deleted in the database".into())),
    }
}

/// Checks that the files of an entry can be imported.
pub(crate) fn validate_files(c: &Compared) -> Vec<String> {
    let mut out = Vec::new();
    let Some(m) = &c.entry else { return out };
    if let Some(p) = &c.problem {
        out.push(format!("{} '{}': {p}", m.design_type, m.name));
        return out;
    }
    for (role, file, bytes) in &c.files {
        if role == "dxl" || role == "metadata" {
            match std::str::from_utf8(bytes) {
                Ok(t) => {
                    if let Err(e) = roxmltree::Document::parse(t) {
                        out.push(format!("{file}: not well-formed XML: {e}"));
                    }
                }
                Err(_) => out.push(format!("{file}: not UTF-8")),
            }
        } else if let Some(u) = m.units.iter().find(|u| format!("source:{}", u.unit) == *role) {
            if u.encoding == "text" && std::str::from_utf8(bytes).is_err() {
                out.push(format!("{file}: not UTF-8 text"));
            }
        }
    }
    out
}

fn text_of(bytes: &[u8], file: &str) -> Result<String> {
    String::from_utf8(bytes.to_vec()).map_err(|_| DominoError::invalid(format!("{file} is not UTF-8")))
}

pub(crate) struct Applied {
    pub current: DesignEntry,
    pub compilation: Option<CompileState>,
    pub messages: Vec<String>,
    pub snapshot_id: Option<String>,
}

/// Imports one element's DXL onto exactly the element with `unid` (see [`import_at_unid`]).
#[allow(clippy::too_many_arguments)]
fn import_text(s: &Session, db: &Database, path: &str, unid: &str, dxl: &str, compile: bool, preserve: bool, snapshot: Option<bool>, messages: &mut Vec<String>) -> Result<(DesignEntry, Option<String>)> {
    let r = import_at_unid(s, db, path, unid, dxl, compile, snapshot, preserve, "before application_import_source")?;
    messages.extend(r.warnings);
    if !r.preserved.is_empty() {
        messages.push(format!("kept items the Designer DXL cannot carry from the previous version: {}", r.preserved.join(", ")));
    }
    messages.extend(r.compile_messages.iter().map(|l: &LogEntry| format!("compiler: {}", l.message)));
    messages.extend(r.log.iter().filter(|l| l.severity != "info" && !r.compile_messages.iter().any(|c| c.message == l.message)).map(|l| format!("importer {}: {}", l.severity, l.message)));
    Ok((r.entry, r.snapshot_id))
}

pub(crate) fn apply(s: &Session, db: &Database, a: &ImportSourceArgs, c: &Compared) -> Result<Applied> {
    let m = c.entry.as_ref().expect("entry");
    let file = |role: &str| c.files.iter().find(|(r, ..)| r == role).map(|(_, f, b)| (f.as_str(), b.as_slice()));
    let mut messages = Vec::new();
    match m.representation {
        Representation::RawDxl if is_singleton(m.design_type) => {
            // The importer replaces the database's singleton of this class (or creates one).
            let (name, bytes) = file("metadata").ok_or_else(|| DominoError::internal("missing file"))?;
            let mut snapshot_id = None;
            if let Some(cur) = &c.current {
                if a.snapshot.unwrap_or(s.config.snapshots.enabled) {
                    snapshot_id = Some(Store::new(&s.config.snapshots).create(db, &a.database_path, std::slice::from_ref(cur), "before application_import_source", None)?.id);
                }
            }
            let r = import_design(s, db, &a.database_path, &text_of(bytes, name)?, ImportModeArg::ReplaceOrCreate, false, Some(false), Some(false), "before application_import_source")?;
            messages.extend(r.warnings);
            messages.extend(r.log.iter().filter(|l| l.severity != "info").map(|l| format!("importer {}: {}", l.severity, l.message)));
            let e = r.created.into_iter().chain(r.replaced).next().ok_or_else(|| DominoError::new(ErrorCode::InvalidDxl, "the importer did not create or replace the element"))?;
            Ok(Applied { current: e, compilation: None, messages, snapshot_id })
        }
        Representation::DesignerDxl | Representation::RawDxl => {
            let (name, bytes) = file(if m.representation == Representation::DesignerDxl { "dxl" } else { "metadata" }).ok_or_else(|| DominoError::internal("missing file"))?;
            let designer = m.representation == Representation::DesignerDxl;
            let (e, snapshot_id) = import_text(s, db, &a.database_path, &m.unid, &text_of(bytes, name)?, a.compile_lotusscript, designer, a.snapshot, &mut messages)?;
            Ok(Applied { current: e, compilation: None, messages, snapshot_id })
        }
        Representation::SourceWithMetadata => {
            let (mname, mbytes) = file("metadata").ok_or_else(|| DominoError::internal("missing metadata"))?;
            let meta_changed = c.db_files.iter().find(|(r, ..)| r == "metadata").is_none_or(|(_, _, b)| b.as_slice() != mbytes);
            let mut snapshot_id = None;
            let target = if meta_changed || c.current.is_none() {
                let (e, sid) = import_text(s, db, &a.database_path, &m.unid, &text_of(mbytes, mname)?, false, false, a.snapshot, &mut messages)?;
                snapshot_id = sid;
                e
            } else {
                let e = c.current.clone().unwrap();
                if a.snapshot.unwrap_or(s.config.snapshots.enabled) {
                    snapshot_id = Some(Store::new(&s.config.snapshots).create(db, &a.database_path, std::slice::from_ref(&e), "before application_import_source", None)?.id);
                }
                e
            };
            let note = open_full(db, &target)?;
            let present = source::native_units(&note, &target, usize::MAX)?;
            let mut ls_changed = false;
            let mut changed = false;
            for u in &m.units {
                let unit = present.iter().find(|p| p.id == u.unit).ok_or_else(|| {
                    DominoError::new(ErrorCode::InvalidDxl, format!("the metadata of '{}' has no '{}' source item to receive {}", m.name, u.unit, u.file))
                })?;
                let (_, bytes) = file(&format!("source:{}", u.unit)).ok_or_else(|| DominoError::internal("missing source file"))?;
                let content = if u.encoding == "binary" {
                    Content::Binary(bytes.to_vec())
                } else {
                    let t = text_of(bytes, &u.file)?;
                    Content::Text(match u.line_ending {
                        Some(le @ (LineEnding::Crlf | LineEnding::Lf)) => source::from_editable(&source::to_editable(&t), le),
                        _ => t,
                    })
                };
                let same = match (&unit.content, &content) {
                    (Content::Text(x), Content::Text(y)) => x == y,
                    (Content::Binary(x), Content::Binary(y)) => x == y,
                    _ => false,
                };
                if !same {
                    source::write_native(&note, unit, &content)?;
                    changed = true;
                    ls_changed |= unit.language == "lotusscript";
                }
            }
            let mut compilation = None;
            if ls_changed && a.compile_lotusscript && compile::has_lotusscript(&note, &target) {
                let r = compile::lotusscript(db, &note);
                if r.status == CompileState::Failed {
                    messages.push(format!(
                        "LotusScript does not compile; saved anyway so the database holds the files' source: {}",
                        r.diagnostics.iter().map(|d| format!("line {}: {}", d.line.unwrap_or(0), d.message)).collect::<Vec<_>>().join("; ")
                    ));
                }
                compilation = Some(r.status);
            }
            if changed || meta_changed {
                repair_import_artifacts(&note)?;
                note.update(0).map_err(|err| if err.code == ErrorCode::ServerUnavailable { err.with_code(ErrorCode::OutcomeUnknown) } else { err })?;
            }
            drop(note);
            Ok(Applied { current: reread(db, &target.unid)?, compilation, messages, snapshot_id })
        }
    }
}

fn run_import(s: &mut Session, a: ImportSourceArgs, preview: bool, include_diffs: bool) -> Result<ImportSourceResult> {
    let root = PathBuf::from(&a.input_dir);
    s.config.filesystem.check(&root)?;
    let manifest = read_manifest(&root)?;
    let dry_run = a.dry_run || preview;
    let access = if dry_run { Access::Read } else { Access::Write };
    s.with_db(&a.database_path, access, |s, db| {
        let layout = Layout::designer();
        let compared = compare(s, db, &Tree { root: &root, layout: &layout, state: None, revisions: None, design: None }, &manifest, &a.design_types, &a.elements)?;
        let mut warnings = Vec::new();
        let id = db.identity()?;
        if manifest.database.replica_id != id.replica_id {
            warnings.push(format!("the files were exported from replica {} ({}), not from this database ({}); elements are matched by UNID", manifest.database.replica_id, manifest.database.database_path, id.replica_id));
        }
        let validation: Vec<String> = if preview { compared.iter().flat_map(validate_files).collect() } else { vec![] };
        let mut actions = Vec::new();
        let mut stop = false;
        let mut imported_any = false;
        for c in &compared {
            let (action, reason) = decide(c.status, a.force);
            let mut act = ImportAction {
                element: element_ref(c),
                status: c.status,
                action: action.into(),
                reason,
                outcome: None,
                revision: None,
                verified: None,
                compilation: None,
                messages: vec![],
                files: if include_diffs && matches!(action, "create" | "update") { file_diffs(c, 65536) } else { vec![] },
                snapshot_id: None,
            };
            if let Some(p) = &c.problem {
                act.action = "skip".into();
                act.reason = Some(p.clone());
            }
            if dry_run || !matches!(act.action.as_str(), "create" | "update") {
                actions.push(act);
                continue;
            }
            if stop {
                act.outcome = Some("not_attempted".into());
                actions.push(act);
                continue;
            }
            match apply(s, db, &a, c) {
                Ok(r) => {
                    imported_any = true;
                    act.outcome = Some(if act.action == "create" { "created" } else { "updated" }.into());
                    act.revision = Some(r.current.revision.clone());
                    act.compilation = r.compilation;
                    act.messages = r.messages;
                    act.snapshot_id = r.snapshot_id;
                    // Verify: the element as now stored exports to the files' content.
                    let base = encode_name(&r.current.name);
                    act.verified = Some(match export_element(s, db, &r.current, &base, r.current.design_type.export_dir()) {
                        Ok(x) => {
                            let ok = role_hash(&x.files) == role_hash(&c.files);
                            if !ok {
                                act.messages.push("the database now exports differently from the files (the importer normalized part of the element); application_diff shows the difference".into());
                            }
                            ok
                        }
                        Err(err) => {
                            act.messages.push(format!("could not verify: {}", err.message));
                            false
                        }
                    });
                }
                Err(err) => {
                    stop = matches!(err.code, ErrorCode::OutcomeUnknown | ErrorCode::ServerUnavailable);
                    act.outcome = Some("failed".into());
                    act.messages.push(format!("{}: {}", err.code.as_str(), err.message));
                }
            }
            actions.push(act);
        }
        if imported_any {
            warnings.push("imported elements are unsigned (DXL import does not keep signatures); sign them with design_sign where they must run with signer rights".into());
        }
        if stop {
            warnings.push("stopped after a write whose outcome is unknown; the remaining elements were not attempted".into());
        }
        let mut summary: BTreeMap<String, usize> = BTreeMap::new();
        let mut by_status: BTreeMap<String, usize> = BTreeMap::new();
        for x in &actions {
            *summary.entry(x.outcome.clone().unwrap_or_else(|| x.action.clone())).or_insert(0) += 1;
            *by_status.entry(status_name(x.status)).or_insert(0) += 1;
        }
        let unverified = actions.iter().filter(|x| x.verified == Some(false)).count();
        if unverified > 0 {
            warnings.push(format!(
                "{unverified} imported element(s) export differently from the files because the importer normalized them (for example added default attributes); run application_export_source to record the database's form in the files"
            ));
        }
        actions.retain(|x| x.action != "none");
        warnings.push(LAYOUT_NOTE.into());
        Ok(ImportSourceResult { dry_run, summary, by_status, actions, validation, warnings })
    })
}

pub fn import_source(s: &mut Session, a: ImportSourceArgs) -> Result<ImportSourceResult> {
    run_import(s, a, false, false)
}

pub fn import_preview(s: &mut Session, a: PreviewArgs) -> Result<ImportSourceResult> {
    let include_diffs = a.include_diffs;
    run_import(
        s,
        ImportSourceArgs { database_path: a.database_path, input_dir: a.input_dir, design_types: a.design_types, elements: a.elements, dry_run: true, force: a.force, compile_lotusscript: true, snapshot: None },
        true,
        include_diffs,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(encode_name("Main Topic"), "Main Topic");
        assert_eq!(encode_name("(All)|x"), "(All)%7Cx");
        assert_eq!(encode_name(".settings/org.eclipse.prefs"), ".settings%2Forg.eclipse.prefs");
        assert_eq!(encode_name("ends."), "ends%2E");
        assert_eq!(encode_name("CON"), "%43ON");
        assert_eq!(encode_name("con.txt"), "%63on.txt");
        assert_eq!(encode_name("50%"), "50%25");
        assert_eq!(with_extension("app.css", "css"), "app.css");
        assert_eq!(with_extension("Routines", "lss"), "Routines.lss");
        assert_eq!(with_extension("logo", ""), "logo.bin");
    }

    #[test]
    fn manifest_paths() {
        let root = Path::new("C:/x");
        assert!(safe_join(root, "design/Forms/a.dxl").is_ok());
        assert!(safe_join(root, "../a").is_err());
        assert!(safe_join(root, "/etc/passwd").is_err());
        assert!(safe_join(root, "C:/Windows/x").is_err());
        assert!(safe_join(root, "").is_err());
    }

    #[test]
    fn normalization() {
        let dxl = "<?xml version='1.0' encoding='utf-8'?>\n<form name='F' xmlns='http://www.lotus.com/dxl' version='14.5'\n maintenanceversion='1.0' replicaid='C1258ECF0036BB2F' designerversion='8.5.3'>\n<noteinfo noteid='1e2' unid='ABC' sequence='5'>\n<created><datetime>19980706T145417,02-04</datetime></created>\n<modified><datetime>20261216T105749,02+01</datetime></modified></noteinfo>\n<updatedby><name>CN=A/O=B</name></updatedby>\n<wassignedby><name>CN=A/O=B</name></wassignedby>\n<item name='$ScriptLib_O'><rawitemdata>AAA=</rawitemdata></item>\n<item name='Keep'><text>x</text></item>\n<body/></form>";
        let n = normalize(dxl, true).unwrap();
        assert!(n.contains("<form name='F' xmlns='http://www.lotus.com/dxl' designerversion='8.5.3'>"), "{n}");
        assert!(n.contains("<noteinfo unid='ABC'><created><datetime>19980706T145417,02-04</datetime></created></noteinfo>"), "{n}");
        assert!(!n.contains("updatedby") && !n.contains("wassignedby") && !n.contains("_O") && !n.contains("modified"), "{n}");
        assert!(n.contains("<item name='Keep'>"));
        assert_eq!(normalize(&n, true).unwrap(), n, "normalization is idempotent");
        assert!(!normalize(dxl, false).unwrap().contains("noteinfo"));
    }

    #[test]
    fn tag_whitespace() {
        assert_eq!(collapse_tag_whitespace("<a\n b='x  y'\n>t  t</a\n><c d=\"é\n\"\n/>"), "<a b='x  y'>t  t</a><c d=\"é\n\"/>");
        assert_eq!(collapse_tag_whitespace("<?xml version='1.0'?>\n<!-- a\n b -->x"), "<?xml version='1.0'?>\n<!-- a\n b -->x");
        let n = normalize("<agent xmlns='x'>\n<noteinfo unid='U'/>\n<code\n event='a'><lotusscript>Sub A\nEnd Sub\n</lotusscript></code>\n<rundata x='1'/></agent>", true).unwrap();
        assert_eq!(n, "<agent xmlns='x'>\n<noteinfo unid='U'></noteinfo>\n<code event='a'><lotusscript>Sub A\nEnd Sub</lotusscript></code></agent>\n");
    }

    #[test]
    fn bases() {
        let mk = |name: &str, unid: &str, t: DesignType| DesignEntry {
            name: name.into(),
            aliases: vec![],
            design_type: t,
            note_id: "1".into(),
            unid: unid.into(),
            note_class: 0,
            flags: String::new(),
            flags_ext: String::new(),
            modified: None,
            revision: String::new(),
            comment: None,
            language: None,
            inherits_from: None,
            prohibit_design_refresh: false,
            hidden_from_notes: false,
            hidden_from_web: false,
            is_private: false,
        };
        let v = vec![mk("Main", "AAAAAAAA11", DesignType::Form), mk("main", "BBBBBBBB22", DesignType::Form), mk("main", "CCCCCCCC33", DesignType::View), mk("a.css", "DDDDDDDD44", DesignType::Stylesheet), mk("A.css", "EEEEEEEE55", DesignType::Stylesheet)];
        assert_eq!(base_names(&v, &Layout::designer()), vec!["Main", "main~BBBBBBBB", "main", "a.css", "A~EEEEEEEE.css"]);
    }
}
