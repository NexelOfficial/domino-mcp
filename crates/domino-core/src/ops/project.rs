//! Projects: a `domino-project.toml` that ties a source tree (for example a Git working copy)
//! to a database, with a configurable directory layout, and keeps the two in sync.
//!
//! A project builds on the source-control format of [`super::srcctl`]: the same file
//! representations, normalization and manifest. It adds
//! - a layout chosen in the project file (`[layout.directories]`: directory → design types);
//! - discovery of new files dropped into a mapped directory (a `.dxl` of any element, or a
//!   `.lss`, `.js`, `.jss`, `.css`, `.xsp`, `.theme`, image or other file resource), which are
//!   created in the database;
//! - renames: a new file in the directory of an element whose files were removed is that
//!   element renamed when its content is unchanged; otherwise the sync asks (see
//!   [`Question`]) and a [`Decision`] answers. Deletions are asked about the same way;
//! - per-database sync state (`<state_dir>/sync-state.json`, not meant for version control):
//!   the hash each element had when it was last in sync with that database. It is the common
//!   base of the three-way comparison, so a manifest shared through Git works with several
//!   databases, and it tells an element deleted in the database from one that is new in the
//!   files;
//! - sync in a direction (push: files → database, pull: database → files, both) with a
//!   conflict policy and optional propagation of deletions.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use serde::{Deserialize, Serialize};

use crate::database::Database;
use crate::design::compile::{self, CompileState};
use crate::design::element::{self, DesignEntry, DesignSelector};
use crate::design::source::{self, Content, Storage, Unit};
use crate::design::DesignType;
use crate::dxl;
use crate::error::{DominoError, ErrorCode, Result};
use crate::{Access, Session};

use super::design::{ImportModeArg, import_at_unid, import_design, open_full, repair_import_artifacts, reread};
use super::dirmeta;
use super::srcctl::{
    self, ChangeStatus, Compared, ElementRef, ExportRequest, ExportTarget, FileDiff, ImportSourceArgs, Layout, Manifest, ManifestEntry, SourceDatabase, Tree,
    entry_files, export_into, file_diffs, primary_file, read_entry_files_as, read_manifest_at, role_hash, safe_join, status_name,
};

/// The `.gitattributes` lines `project_init` adds to the project directory: files are compared
/// byte for byte, so Git must not convert line endings (the manifest records the line endings
/// each source had in the database).
pub fn gitattributes(root: &str, manifest: &str) -> String {
    let root = root.replace('\\', "/");
    let root = root.trim_matches('/');
    let body = if root.is_empty() || root == "." { "* -text\n".to_string() } else { format!("/{root}/** -text\n/{} -text\n", manifest.replace('\\', "/")) };
    format!("# domino-mcp compares the design sources byte for byte: no line-ending conversion.\n{body}")
}

/// File name of a project file.
pub const PROJECT_FILE: &str = "domino-project.toml";
const STATE_FILE: &str = "sync-state.json";

fn yes() -> bool {
    true
}

fn io_err(path: &Path, e: std::io::Error) -> DominoError {
    DominoError::new(ErrorCode::InvalidParameter, format!("{}: {e}", path.display()))
}

// ---------------------------------------------------------------------------------------------
// Project file
// ---------------------------------------------------------------------------------------------

/// `domino-project.toml`: what a project syncs, where, and how.
#[derive(Debug, Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectFile {
    #[serde(default)]
    pub project: ProjectSection,
    pub database: DatabaseSection,
    #[serde(default)]
    pub source: SourceSection,
    #[serde(default)]
    pub layout: LayoutSection,
    #[serde(default)]
    pub sync: SyncSection,
    #[serde(default)]
    pub watch: WatchSection,
}

/// `[project]`: descriptive only.
#[derive(Debug, Clone, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectSection {
    /// Project name.
    pub name: Option<String>,
    /// Free text.
    pub description: Option<String>,
}

/// `[database]`: the database the project syncs with.
#[derive(Debug, Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DatabaseSection {
    /// Target database: a path relative to the Notes data directory (`apps/crm.nsf`), an
    /// absolute path, or `server!!path`. The environment variable DOMINO_PROJECT_DATABASE
    /// overrides it, so each developer can sync the same files with their own copy.
    pub path: String,
}

/// `[source]`: where the files are.
#[derive(Debug, Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SourceSection {
    /// Directory that holds the layout directories, relative to the project file.
    #[serde(default = "default_root")]
    pub root: String,
    /// The manifest (element identities, file names and content hashes), relative to the
    /// project file. Commit it with the sources.
    #[serde(default = "default_manifest")]
    pub manifest: String,
    /// Directory for local state (per-database sync state), relative to the project file. It
    /// gets its own `.gitignore`; do not commit it.
    #[serde(default = "default_state_dir")]
    pub state_dir: String,
}

fn default_root() -> String {
    ".".into()
}
fn default_manifest() -> String {
    "domino-manifest.json".into()
}
fn default_state_dir() -> String {
    ".domino".into()
}

impl Default for SourceSection {
    fn default() -> Self {
        SourceSection { root: default_root(), manifest: default_manifest(), state_dir: default_state_dir() }
    }
}

/// Starting point of the layout.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LayoutPreset {
    /// Every design type in its Designer-style directory (`Forms`, `Views`, `Code/Agents`,
    /// `Resources/Files`, ...); `directories` moves types elsewhere.
    #[default]
    Designer,
    /// Only the design types listed in `directories` are synced.
    None,
}

/// One design type or several.
#[derive(Debug, Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum TypeList {
    One(DesignType),
    Many(Vec<DesignType>),
}

impl TypeList {
    pub fn types(&self) -> Vec<DesignType> {
        match self {
            TypeList::One(t) => vec![*t],
            TypeList::Many(v) => v.clone(),
        }
    }
}

/// `[layout]`: which directory holds which design types.
#[derive(Debug, Clone, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LayoutSection {
    /// designer (default) or none.
    #[serde(default)]
    pub preset: LayoutPreset,
    /// Directory (relative to the source root) → design type or list of design types, e.g.
    /// `"Forms" = "form"`, `"Code/Libraries" = ["script_library", "javascript_library"]`.
    #[serde(default)]
    pub directories: BTreeMap<String, TypeList>,
    /// Design types never synced.
    #[serde(default)]
    pub exclude: Vec<DesignType>,
}

/// Which way a sync goes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    /// Files → database: changes and new files in the source tree are imported.
    #[default]
    Push,
    /// Database → files: changes in the database are exported.
    Pull,
    /// Both: file changes are imported and database changes exported.
    Both,
}

/// What to do with an element changed on both sides, or changed on the side a one-way sync
/// does not read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConflictPolicy {
    /// Leave it and report it.
    #[default]
    Skip,
    /// The files win: import them over the database's version.
    Files,
    /// The database wins: export it over the files.
    Database,
}

/// `[sync]`: defaults for `project_sync`; the tool's arguments override them.
#[derive(Debug, Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SyncSection {
    /// push (default), pull or both.
    #[serde(default)]
    pub direction: Direction,
    /// skip (default), files or database.
    #[serde(default)]
    pub conflicts: ConflictPolicy,
    /// Propagate deletions: delete database elements whose files were removed (push) and
    /// remove the files of elements deleted in the database (pull). Default false.
    #[serde(default)]
    pub delete: bool,
    /// Compile imported LotusScript. Default true.
    #[serde(default = "yes")]
    pub compile_lotusscript: bool,
    /// Sign imported and created elements with the current Notes ID (needs the `signing`
    /// feature). Default false.
    #[serde(default)]
    pub sign: bool,
    /// Snapshot elements before they are replaced or deleted (default: snapshots.enabled).
    pub snapshot: Option<bool>,
}

impl Default for SyncSection {
    fn default() -> Self {
        SyncSection { direction: Direction::Push, conflicts: ConflictPolicy::Skip, delete: false, compile_lotusscript: true, sign: false, snapshot: None }
    }
}

/// `[watch]`: `domino-mcp project sync --watch`.
#[derive(Debug, Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WatchSection {
    /// How often the source tree is scanned for changes, in milliseconds. Default 1000.
    #[serde(default = "default_interval")]
    pub interval_ms: u64,
    /// Changes must be quiet this long before a sync starts, in milliseconds. Default 500.
    #[serde(default = "default_debounce")]
    pub debounce_ms: u64,
    /// When the sync direction is pull or both: how often the database's design modification
    /// time is checked, in seconds (0: never). Default 10.
    #[serde(default = "default_poll")]
    pub database_poll_seconds: u64,
}

fn default_interval() -> u64 {
    1000
}
fn default_debounce() -> u64 {
    500
}
fn default_poll() -> u64 {
    10
}

impl Default for WatchSection {
    fn default() -> Self {
        WatchSection { interval_ms: default_interval(), debounce_ms: default_debounce(), database_poll_seconds: default_poll() }
    }
}

/// A project file with its paths resolved.
#[derive(Debug, Clone)]
pub struct LoadedProject {
    pub file: PathBuf,
    pub dir: PathBuf,
    pub root: PathBuf,
    pub manifest_path: PathBuf,
    pub state_path: PathBuf,
    pub database_path: String,
    pub layout: Layout,
    pub config: ProjectFile,
}

/// Resolves a project path: the project file, or a directory holding `domino-project.toml`.
pub fn project_file_path(path: &Path) -> PathBuf {
    if path.is_dir() { path.join(PROJECT_FILE) } else { path.to_path_buf() }
}

fn rel_path(dir: &Path, rel: &str, what: &str) -> Result<PathBuf> {
    if rel == "." || rel.is_empty() {
        return Ok(dir.to_path_buf());
    }
    let p = Path::new(rel);
    if p.is_absolute() || p.components().any(|c| matches!(c, std::path::Component::ParentDir | std::path::Component::Prefix(_))) {
        return Err(DominoError::invalid(format!("{what} '{rel}' must be a relative path below the project directory")));
    }
    Ok(dir.join(p))
}

/// Builds the layout a project file describes.
pub fn layout_of(l: &LayoutSection) -> Result<Layout> {
    let mut pairs: Vec<(String, Vec<DesignType>)> = Vec::new();
    let listed: HashSet<DesignType> = l.directories.values().flat_map(TypeList::types).collect();
    if l.preset == LayoutPreset::Designer {
        for (dir, types) in Layout::prefixed("").directories() {
            let rest: Vec<DesignType> = types.into_iter().filter(|t| !listed.contains(t)).collect();
            if !rest.is_empty() {
                pairs.push((dir, rest));
            }
        }
    }
    for (dir, list) in &l.directories {
        pairs.push((dir.clone(), list.types()));
    }
    // Directories may be nested: discovery only looks at the files directly inside each one.
    Ok(Layout::from_dirs(pairs.iter().map(|(d, t)| (d.as_str(), t.as_slice())))?.without(&l.exclude))
}

/// Parses a project file's text.
pub fn parse(text: &str) -> Result<ProjectFile> {
    toml::from_str(text).map_err(|e| DominoError::invalid(format!("not a valid project file: {e}")))
}

/// Loads and validates a project file.
pub fn load(path: &Path) -> Result<LoadedProject> {
    let file = project_file_path(path);
    let text = std::fs::read_to_string(&file).map_err(|e| io_err(&file, e))?;
    let config = parse(&text).map_err(|e| DominoError::invalid(format!("{}: {}", file.display(), e.message)))?;
    let dir = file.parent().map(Path::to_path_buf).unwrap_or_default();
    let root = rel_path(&dir, &config.source.root, "source.root")?;
    let manifest_path = rel_path(&dir, &config.source.manifest, "source.manifest")?;
    let state_path = rel_path(&dir, &config.source.state_dir, "source.state_dir")?.join(STATE_FILE);
    let layout = layout_of(&config.layout)?;
    let database_path = std::env::var("DOMINO_PROJECT_DATABASE").ok().filter(|v| !v.trim().is_empty()).unwrap_or_else(|| config.database.path.clone());
    if database_path.trim().is_empty() {
        return Err(DominoError::invalid(format!("{}: database.path is empty", file.display())));
    }
    Ok(LoadedProject { file, dir, root, manifest_path, state_path, database_path, layout, config })
}

/// A TOML basic string.
fn toml_str(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n"))
}

/// The text `project_init` writes: every setting with its default, and the Designer layout
/// spelled out so it can be edited.
pub fn template(name: &str, database_path: &str, root: &str) -> String {
    let mut dirs = String::new();
    for (dir, types) in Layout::prefixed("").directories() {
        let v = if types.len() == 1 { format!("\"{}\"", types[0]) } else { format!("[{}]", types.iter().map(|t| format!("\"{t}\"")).collect::<Vec<_>>().join(", ")) };
        dirs.push_str(&format!("\"{dir}\" = {v}\n"));
    }
    format!(
        r#"# domino-mcp project: ties this source tree to a Notes/Domino database.
# Reference: https://github.com/NexelOfficial/domino-mcp (docs/projects.md)

[project]
name = {name}

[database]
# Local path (relative to the Notes data directory or absolute) or "server!!path".
# DOMINO_PROJECT_DATABASE overrides it, so each developer can use their own copy.
path = {db}

[source]
# Directory holding the layout directories below, relative to this file.
root = {root}
# Element identities and content hashes: commit it with the sources.
manifest = "domino-manifest.json"
# Local sync state per database: not for version control (it has its own .gitignore).
state_dir = ".domino"

[layout]
# "none": only the directories listed below are synced. "designer": start from the built-in
# Designer-style layout and use the list below to move some types elsewhere.
preset = "none"
# Design types never synced, e.g. ["database_icon", "about_document"].
exclude = []

[layout.directories]
# Directory (relative to source.root) = design type, or a list of design types.
{dirs}
[sync]
# push: files -> database; pull: database -> files; both.
direction = "push"
# Elements changed on both sides (or on the side the direction does not read):
# "skip" (report them), "files" (files win) or "database" (database wins).
conflicts = "skip"
# Propagate deletions (removed files delete database elements and vice versa).
delete = false
compile_lotusscript = true
# Sign imported elements with your Notes ID (needs the "signing" feature).
sign = false

[watch]
interval_ms = 1000
debounce_ms = 500
# With direction "pull" or "both": how often to check the database for design changes.
database_poll_seconds = 10
"#,
        name = toml_str(name),
        db = toml_str(database_path),
        root = toml_str(root),
    )
}

// ---------------------------------------------------------------------------------------------
// Sync state
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Default, Serialize, Deserialize)]
struct StateFile {
    #[serde(default)]
    databases: BTreeMap<String, DbState>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct DbState {
    database_path: String,
    /// The domino-mcp version that wrote the state: revisions recorded by another version are
    /// not trusted, since its export (normalization) may differ.
    #[serde(default)]
    generator: String,
    /// UNID (upper case) → hash of the element when it was last in sync.
    #[serde(default)]
    elements: BTreeMap<String, String>,
    /// UNID (upper case) → the element's database revision when it was last in sync.
    #[serde(default)]
    revisions: BTreeMap<String, String>,
}

fn generator() -> String {
    format!("domino-mcp {}", env!("CARGO_PKG_VERSION"))
}

fn load_state(path: &Path) -> StateFile {
    std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save_state(path: &Path, st: &StateFile) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| io_err(dir, e))?;
        let ignore = dir.join(".gitignore");
        if !ignore.exists() {
            std::fs::write(&ignore, "# Local domino-mcp state: not for version control.\n*\n").map_err(|e| io_err(&ignore, e))?;
        }
    }
    let text = serde_json::to_string_pretty(st).map_err(|e| DominoError::internal(e.to_string()))? + "\n";
    srcctl::write_if_changed(path, text.as_bytes())?;
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Discovery of new files
// ---------------------------------------------------------------------------------------------

/// Reverses the file name encoding (`%XX` → byte).
pub fn decode_name(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() && b[i + 1].is_ascii_hexdigit() && b[i + 2].is_ascii_hexdigit() {
            let hex = |c: u8| (c as char).to_digit(16).unwrap_or(0) as u8;
            out.push(hex(b[i + 1]) * 16 + hex(b[i + 2]));
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[derive(Debug, Clone)]
enum NewKind {
    /// A DXL file of one design element: a whole DXL document (with the UNID it names, if any),
    /// or an element file holding only the content of a `<tag>` element.
    Dxl { unid: Option<String>, tag: Option<String> },
    /// A source or resource file.
    Source { companion: Option<String> },
}

#[derive(Debug, Clone)]
struct NewFile {
    file: String,
    design_type: DesignType,
    name: String,
    kind: NewKind,
}

/// A file in a layout directory that sync does not handle.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct IgnoredFile {
    pub file: String,
    pub reason: String,
}

fn dxl_type(tag: &str) -> Option<DesignType> {
    Some(match tag {
        "form" => DesignType::Form,
        "subform" => DesignType::Subform,
        "page" => DesignType::Page,
        "frameset" => DesignType::Frameset,
        "view" => DesignType::View,
        "folder" => DesignType::Folder,
        "navigator" => DesignType::Navigator,
        "sharedcolumn" => DesignType::SharedColumn,
        "sharedfield" => DesignType::SharedField,
        "outline" => DesignType::Outline,
        "agent" => DesignType::Agent,
        "scriptlibrary" => DesignType::ScriptLibrary,
        "databasescript" => DesignType::DatabaseScript,
        "sharedactions" => DesignType::SharedAction,
        "imageresource" => DesignType::ImageResource,
        "stylesheetresource" => DesignType::Stylesheet,
        "fileresource" => DesignType::FileResource,
        _ => return None,
    })
}

/// The design type a new source file becomes in a directory holding `types`, and its element
/// name.
fn source_type(file_name: &str, types: &[DesignType]) -> Option<(DesignType, String)> {
    let has = |t| types.contains(&t);
    let (stem, ext) = match file_name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, e.to_ascii_lowercase()),
        _ => (file_name, String::new()),
    };
    let full = decode_name(file_name);
    let short = decode_name(stem);
    let pick = match ext.as_str() {
        "lss" if has(DesignType::ScriptLibrary) => (DesignType::ScriptLibrary, short),
        "js" if has(DesignType::JavascriptLibrary) => (DesignType::JavascriptLibrary, short),
        "jss" if has(DesignType::ServerJavascriptLibrary) => (DesignType::ServerJavascriptLibrary, short),
        "css" if has(DesignType::Stylesheet) => (DesignType::Stylesheet, full),
        "xsp" if has(DesignType::Xpage) => (DesignType::Xpage, full),
        "xsp" if has(DesignType::CustomControl) => (DesignType::CustomControl, full),
        "theme" if has(DesignType::Theme) => (DesignType::Theme, full),
        "png" | "gif" | "jpg" | "jpeg" if has(DesignType::ImageResource) => (DesignType::ImageResource, full),
        _ if has(DesignType::FileResource) => (DesignType::FileResource, full),
        _ => return None,
    };
    Some(pick)
}

/// Files in the layout directories that the manifest does not list. Only files directly in a
/// layout directory are considered.
fn discover(root: &Path, layout: &Layout, manifest: &Manifest, only: Option<&HashSet<String>>) -> (Vec<NewFile>, Vec<IgnoredFile>) {
    let known: HashSet<String> = manifest.elements.iter().flat_map(entry_files).map(|f| f.to_lowercase()).collect();
    let mut found = Vec::new();
    let mut ignored = Vec::new();
    for (dir, types) in layout.directories() {
        let Ok(rd) = std::fs::read_dir(root.join(&dir)) else { continue };
        let mut names: Vec<String> = rd.filter_map(|e| e.ok()).filter(|e| e.file_type().is_ok_and(|t| t.is_file())).filter_map(|e| e.file_name().into_string().ok()).collect();
        names.sort();
        let lower: HashSet<String> = names.iter().map(|n| n.to_lowercase()).collect();
        for n in &names {
            let rel = format!("{dir}/{n}");
            let l = n.to_lowercase();
            if n.starts_with('.') || known.contains(&rel.to_lowercase()) || only.is_some_and(|o| !o.contains(&rel.to_lowercase())) {
                continue;
            }
            if l == dirmeta::META_FILE {
                continue;
            }
            if l.ends_with(".xsp-config") {
                let xsp = format!("{}.xsp", &n[..n.len() - ".xsp-config".len()]).to_lowercase();
                if !lower.contains(&xsp) {
                    ignored.push(IgnoredFile { file: rel, reason: "a custom control configuration without its .xsp file".into() });
                }
                continue;
            }
            if l.ends_with(".dxl") {
                let text = std::fs::read_to_string(root.join(&dir).join(n)).map_err(|e| e.to_string());
                if let Some(t) = text.as_ref().ok().filter(|t| !dirmeta::is_whole_dxl(t)) {
                    // An element file: the content of one element, named after the file unless
                    // its root element has a name attribute.
                    match roxmltree::Document::parse(t.trim_start_matches('\u{feff}')) {
                        Ok(doc) => {
                            let root_el = doc.root_element();
                            let tag = root_el.tag_name().name().to_string();
                            match dxl_type(&tag).filter(|t| types.contains(t)) {
                                Some(t) => {
                                    let name = root_el.attribute("name").map(str::to_string).unwrap_or_else(|| decode_name(&n[..n.len() - 4]));
                                    found.push(NewFile { file: rel, design_type: t, name, kind: NewKind::Dxl { unid: None, tag: Some(tag) } });
                                }
                                None => ignored.push(IgnoredFile { file: rel, reason: format!("<{tag}> is not a design element this directory holds") }),
                            }
                        }
                        Err(e) => ignored.push(IgnoredFile { file: rel, reason: format!("not well-formed XML: {e}") }),
                    }
                    continue;
                }
                let parsed = text.and_then(|t| dxl::elements(&t).map_err(|e| e.message));
                match parsed {
                    Ok(els) => {
                        let designs: Vec<_> = els.iter().filter(|e| e.kind == "design").collect();
                        if designs.len() != 1 {
                            ignored.push(IgnoredFile { file: rel, reason: format!("DXL must hold exactly one design element (found {})", designs.len()) });
                            continue;
                        }
                        let d = designs[0];
                        let t = dxl_type(&d.tag).filter(|t| types.contains(t)).unwrap_or(types[0]);
                        let name = d.name.clone().unwrap_or_else(|| decode_name(&n[..n.len() - 4]));
                        found.push(NewFile { file: rel, design_type: t, name, kind: NewKind::Dxl { unid: d.unid.clone(), tag: None } });
                    }
                    Err(e) => ignored.push(IgnoredFile { file: rel, reason: format!("not valid DXL: {e}") }),
                }
                continue;
            }
            match source_type(n, &types) {
                Some((t, name)) => {
                    let companion = if t == DesignType::CustomControl {
                        let cfg = format!("{}.xsp-config", &n[..n.len() - 4]);
                        names.iter().find(|x| x.eq_ignore_ascii_case(&cfg)).map(|x| format!("{dir}/{x}"))
                    } else {
                        None
                    };
                    found.push(NewFile { file: rel, design_type: t, name, kind: NewKind::Source { companion } });
                }
                None => ignored.push(IgnoredFile {
                    file: rel,
                    reason: format!("no design type of this directory ({}) is created from such a file", types.iter().map(|t| t.as_str()).collect::<Vec<_>>().join(", ")),
                }),
            }
        }
    }
    (found, ignored)
}

/// Creates the element for a new file. Returns the new element and messages.
fn create_new(s: &mut Session, db: &Database, p: &LoadedProject, compile_ls: bool, f: &NewFile) -> Result<(DesignEntry, Vec<String>, Option<CompileState>)> {
    let path = safe_join(&p.root, &f.file)?;
    let bytes = std::fs::read(&path).map_err(|e| io_err(&path, e))?;
    let text = || String::from_utf8(bytes.clone()).map_err(|_| DominoError::invalid(format!("{} is not UTF-8 text", f.file)));
    let mut messages = Vec::new();
    match &f.kind {
        NewKind::Dxl { unid, tag } => {
            let t = match tag {
                Some(tag) => dirmeta::join(Some(&text()?), &dirmeta::new_shell(tag, &f.name)).map_err(|e| DominoError::invalid(format!("{}: {}", f.file, e.message)))?,
                None => text()?,
            };
            let e = match unid {
                Some(u) => {
                    let r = import_at_unid(s, db, &p.database_path, u, &t, compile_ls, Some(false), false, "project_sync")?;
                    messages.extend(r.warnings);
                    messages.extend(r.compile_messages.iter().map(|l| format!("compiler: {}", l.message)));
                    r.entry
                }
                None => {
                    let r = import_design(s, db, &p.database_path, &t, ImportModeArg::Create, compile_ls, Some(false), Some(false), "project_sync")?;
                    messages.extend(r.warnings);
                    messages.extend(r.compile_messages.iter().map(|l| format!("compiler: {}", l.message)));
                    r.created.into_iter().chain(r.replaced).next().ok_or_else(|| DominoError::new(ErrorCode::InvalidDxl, "the importer did not create the element"))?
                }
            };
            if e.design_type != f.design_type {
                messages.push(format!("the element was classified as {}, expected {} in this directory", e.design_type, f.design_type));
            }
            Ok((e, messages, None))
        }
        NewKind::Source { .. } if f.design_type == DesignType::ScriptLibrary => {
            // An empty LotusScript library from DXL, then the source written natively.
            let shell = format!(
                "<?xml version='1.0' encoding='utf-8'?>\n<scriptlibrary name='{}' xmlns='http://www.lotus.com/dxl'><code event='options'><lotusscript>Option Public\n</lotusscript></code></scriptlibrary>",
                dxl::escape(&f.name)
            );
            let r = import_design(s, db, &p.database_path, &shell, ImportModeArg::Create, false, Some(false), Some(false), "project_sync")?;
            let e = r.created.into_iter().next().ok_or_else(|| DominoError::new(ErrorCode::InvalidDxl, "the importer did not create the script library"))?;
            let note = open_full(db, &e)?;
            let unit = Unit { id: "source".into(), location: String::new(), language: "lotusscript".into(), storage: Storage::ScriptLib, content: Content::Text(String::new()) };
            let src = text()?;
            let src = source::from_editable(&source::to_editable(&src), source::line_ending(&src));
            source::write_native(&note, &unit, &Content::Text(src))?;
            let mut compilation = None;
            if compile_ls && compile::has_lotusscript(&note, &e) {
                let c = compile::lotusscript(db, &note);
                if c.status == CompileState::Failed {
                    messages.push(format!(
                        "LotusScript does not compile; saved anyway: {}",
                        c.diagnostics.iter().map(|d| format!("line {}: {}", d.line.unwrap_or(0), d.message)).collect::<Vec<_>>().join("; ")
                    ));
                }
                compilation = Some(c.status);
            }
            repair_import_artifacts(&note)?;
            note.update(0)?;
            drop(note);
            Ok((reread(db, &e.unid)?, messages, compilation))
        }
        NewKind::Source { companion } => {
            let binary = matches!(f.design_type, DesignType::FileResource | DesignType::ImageResource);
            let config = match companion {
                Some(c) => {
                    let cp = safe_join(&p.root, c)?;
                    Some(std::fs::read_to_string(&cp).map_err(|e| io_err(&cp, e))?)
                }
                None => None,
            };
            let r = super::resource::create_resource(
                s,
                super::resource::CreateResourceArgs {
                    database_path: p.database_path.clone(),
                    design_type: f.design_type,
                    name: f.name.clone(),
                    content: if binary { None } else { Some(text()?) },
                    content_base64: if binary { Some(B64.encode(&bytes)) } else { None },
                    mime_type: None,
                    config,
                    aliases: vec![],
                    dry_run: false,
                },
            )?;
            messages.extend(r.warnings);
            let e = r.element.ok_or_else(|| DominoError::internal("no element created"))?;
            Ok((e, messages, None))
        }
    }
}

// ---------------------------------------------------------------------------------------------
// project_sync / project_status
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SyncArgs {
    /// Absolute path of the project file (domino-project.toml) or of its directory.
    pub project_path: String,
    /// push, pull or both (default: sync.direction).
    pub direction: Option<Direction>,
    /// skip, files or database (default: sync.conflicts).
    pub conflicts: Option<ConflictPolicy>,
    /// Propagate deletions (default: sync.delete).
    pub delete: Option<bool>,
    /// Report the plan without writing anything (default false).
    #[serde(default)]
    pub dry_run: bool,
    /// Include unified diffs (database → files) of the elements to import or export.
    #[serde(default)]
    pub include_diffs: bool,
    /// Limit the sync to these files (absolute, or relative to the source root) and the
    /// elements they belong to. Used by watch mode; empty: the whole project.
    #[serde(default)]
    pub paths: Vec<String>,
    /// Answers to the questions of an earlier sync or status (see `questions`).
    #[serde(default)]
    pub decisions: Vec<Decision>,
}

/// An answer to a [`Question`]. Files are relative to the source root (or absolute).
#[derive(Debug, Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(tag = "decision", rename_all = "snake_case", deny_unknown_fields)]
pub enum Decision {
    /// The new file `to` is the element whose file was `from`, renamed: it keeps its UNID and
    /// takes the name of the new file.
    Rename { from: String, to: String },
    /// The new file is a new element.
    Create { file: String },
    /// Propagate the deletion of the element whose file is `file`: delete it from the database
    /// (its files were removed) or remove its files (it was deleted in the database).
    Delete { file: String },
    /// Undo the deletion: restore the files from the database, or re-create the element in the
    /// database from the files.
    Restore { file: String },
}

/// Something only the user can decide; answered with a [`Decision`] in the next sync.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Question {
    /// rename_or_create: a new file may be an element whose file was renamed (decide rename or
    /// create); delete_or_restore: an element was deleted on one side (decide delete or
    /// restore).
    pub kind: String,
    /// The new file (rename_or_create) or the deleted element's file (delete_or_restore).
    pub file: String,
    /// delete_or_restore: the element.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub element: Option<ElementRef>,
    /// delete_or_restore: where the element was deleted: files or database.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deleted_in: Option<String>,
    /// rename_or_create: the elements whose files were removed from the same directory, most
    /// similar first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub candidates: Vec<RenameCandidate>,
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct RenameCandidate {
    /// The element's previous file.
    pub file: String,
    pub element: ElementRef,
    /// Similarity of the new file's content to the element's (0 to 1; 1: only renamed).
    pub similarity: f64,
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StatusArgs {
    /// Absolute path of the project file (domino-project.toml) or of its directory.
    pub project_path: String,
    /// push, pull or both (default: sync.direction): the direction the plan is made for.
    pub direction: Option<Direction>,
    /// skip, files or database (default: sync.conflicts).
    pub conflicts: Option<ConflictPolicy>,
    /// Include unified diffs (database → files) of the elements to import or export.
    #[serde(default)]
    pub include_diffs: bool,
    /// Answers to questions, to see the plan they lead to.
    #[serde(default)]
    pub decisions: Vec<Decision>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct SyncAction {
    /// The element (for a new file: its type and name; the UNID is known after creation).
    pub element: ElementRef,
    /// The comparison status, or `new_file` for a file no manifest entry lists.
    pub status: String,
    /// import (files → database), create (new file), rename (a renamed file: the element takes
    /// its name), export (database → files), delete (from the database), remove_files, forget
    /// (gone from both: drop the manifest entry), move (files relocated to the layout) or skip.
    pub action: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The file the element was found in (new files, renames).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// done, failed or not_attempted (absent in a dry run).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
    /// Imports: the element re-exported after the import matches the files. When false the
    /// files were rewritten with the database's form of the element.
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
pub struct SyncResult {
    pub dry_run: bool,
    pub project: String,
    pub database_path: String,
    pub direction: Direction,
    pub conflicts: ConflictPolicy,
    pub delete: bool,
    /// Counts per action (dry run) or per action and outcome.
    pub summary: BTreeMap<String, usize>,
    /// Element counts per comparison status.
    pub by_status: BTreeMap<String, usize>,
    /// Everything that was (or would be) done or skipped; unchanged elements are only counted.
    pub actions: Vec<SyncAction>,
    /// Decisions the sync needs (the elements concerned were skipped): answer them with
    /// `decisions` in the next sync.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub questions: Vec<Question>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ignored_files: Vec<IgnoredFile>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub files_written: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub files_removed: Vec<String>,
    /// The database's design modification time after the sync (watch mode compares it).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub design_modified: Option<String>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Act {
    None,
    Import,
    Export,
    Delete,
    RemoveFiles,
    Forget,
    Move,
    Rename,
    Skip,
}

impl Act {
    fn name(self) -> &'static str {
        match self {
            Act::None => "none",
            Act::Import => "import",
            Act::Export => "export",
            Act::Delete => "delete",
            Act::RemoveFiles => "remove_files",
            Act::Forget => "forget",
            Act::Move => "move",
            Act::Rename => "rename",
            Act::Skip => "skip",
        }
    }
}

/// Decides what a sync does with a compared element.
fn plan(c: &Compared, dir: Direction, conflicts: ConflictPolicy, delete: bool) -> (Act, Option<String>) {
    let push = dir != Direction::Pull;
    let pull = dir != Direction::Push;
    let s = |m: &str| Some(m.to_string());
    match c.status {
        ChangeStatus::Unchanged => {
            let a: HashSet<String> = c.files.iter().map(|(_, f, _)| f.to_lowercase()).collect();
            let b: HashSet<String> = c.db_files.iter().map(|(_, f, _)| f.to_lowercase()).collect();
            if a != b { (Act::Move, s("the layout puts the files elsewhere")) } else { (Act::None, None) }
        }
        ChangeStatus::ModifiedInFiles if push => (Act::Import, None),
        ChangeStatus::ModifiedInFiles if conflicts == ConflictPolicy::Database => (Act::Export, s("conflicts=database: the database's version replaces the changed files")),
        ChangeStatus::ModifiedInFiles => (Act::Skip, s("changed in the files; push to import it")),
        ChangeStatus::OnlyInFiles if push => (Act::Import, None),
        ChangeStatus::OnlyInFiles => (Act::Skip, s("only in the files; push to create it")),
        ChangeStatus::DeletedInFiles if c.current.is_none() => (Act::Forget, s("gone from the files and the database")),
        ChangeStatus::DeletedInFiles if push && delete => (Act::Delete, None),
        ChangeStatus::DeletedInFiles if push => (Act::Skip, s("its files were removed; sync with delete=true to delete it from the database")),
        ChangeStatus::DeletedInFiles if conflicts == ConflictPolicy::Database => (Act::Export, s("conflicts=database: the files are restored from the database")),
        ChangeStatus::DeletedInFiles => (Act::Skip, s("its files were removed; push with delete=true to delete it from the database")),
        ChangeStatus::ModifiedInDatabase if pull => (Act::Export, None),
        ChangeStatus::ModifiedInDatabase if conflicts == ConflictPolicy::Files => (Act::Import, s("conflicts=files: the files replace the database's changes")),
        ChangeStatus::ModifiedInDatabase => (Act::Skip, s("changed in the database; pull to export it")),
        ChangeStatus::OnlyInDatabase if pull => (Act::Export, None),
        ChangeStatus::OnlyInDatabase => (Act::Skip, s("only in the database; pull to add it to the files")),
        ChangeStatus::DeletedInDatabase if pull && delete => (Act::RemoveFiles, None),
        ChangeStatus::DeletedInDatabase if pull => (Act::Skip, s("deleted in the database; sync with delete=true to remove its files")),
        ChangeStatus::DeletedInDatabase if conflicts == ConflictPolicy::Files => (Act::Import, s("conflicts=files: re-created from the files")),
        ChangeStatus::DeletedInDatabase => (Act::Skip, s("deleted in the database; pull with delete=true to remove its files")),
        ChangeStatus::Conflict => match conflicts {
            ConflictPolicy::Files if !c.files.is_empty() => (Act::Import, s("conflicts=files: the files win")),
            ConflictPolicy::Database if c.current.is_some() => (Act::Export, s("conflicts=database: the database wins")),
            _ => (Act::Skip, Some(c.problem.clone().unwrap_or_else(|| "changed in both the files and the database; choose conflicts=files or conflicts=database".into()))),
        },
    }
}

/// Records the elements found unchanged: their hash and current database revision.
fn record_unchanged(dbst: &mut DbState, compared: &[Compared]) {
    // Revisions recorded by another version are dropped wholesale (see DbState::generator).
    if dbst.generator != generator() {
        dbst.revisions.clear();
    }
    for c in compared.iter().filter(|c| c.status == ChangeStatus::Unchanged) {
        let (Some(m), Some(cur)) = (&c.entry, &c.current) else { continue };
        let u = m.unid.to_uppercase();
        dbst.elements.insert(u.clone(), role_hash(&c.files));
        if cur.unid.eq_ignore_ascii_case(&m.unid) {
            dbst.revisions.insert(u, cur.revision.clone());
        }
    }
}

/// The LotusScript libraries a source `Use`s.
fn uses(source: &str) -> Vec<String> {
    static USE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r#"(?im)^\s*use\s+"([^"]+)""#).unwrap());
    USE.captures_iter(source).map(|c| c[1].to_lowercase()).collect()
}

/// How deep each library is in the `Use` graph of `libs` (name → used names, lower case): a
/// library comes after the ones it uses.
fn use_depths(libs: &HashMap<String, Vec<String>>) -> HashMap<String, usize> {
    fn depth(n: &str, libs: &HashMap<String, Vec<String>>, memo: &mut HashMap<String, usize>, path: &mut Vec<String>) -> usize {
        if let Some(d) = memo.get(n) {
            return *d;
        }
        if path.iter().any(|p| p == n) {
            return 0; // a cycle: the compiler reports it
        }
        path.push(n.to_string());
        let d = libs.get(n).map_or(0, |u| u.iter().filter(|x| libs.contains_key(*x)).map(|x| depth(x, libs, memo, path) + 1).max().unwrap_or(0));
        path.pop();
        memo.insert(n.to_string(), d);
        d
    }
    let mut memo = HashMap::new();
    for n in libs.keys() {
        depth(n, libs, &mut memo, &mut Vec::new());
    }
    memo
}

fn import_rank(t: Option<DesignType>) -> usize {
    match t {
        Some(DesignType::ScriptLibrary | DesignType::JavaLibrary) => 0,
        Some(DesignType::JavascriptLibrary | DesignType::ServerJavascriptLibrary | DesignType::DatabaseScript) => 1,
        Some(DesignType::SharedField | DesignType::SharedColumn | DesignType::SharedAction | DesignType::Subform) => 2,
        _ => 3,
    }
}

/// A new file that may be an element whose files were removed, renamed.
struct RenamePair {
    /// The compared element.
    ci: usize,
    /// The new file.
    k: usize,
    /// The element's manifest entry with its files at the new file's name.
    entry: ManifestEntry,
    /// The new file joined with the element's metadata entry.
    files: Vec<(String, String, Vec<u8>)>,
    similarity: f64,
    /// The new file holds exactly the element's content: only its name changed.
    exact: bool,
}

fn file_stem(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(a, _)| a)
}

/// `m` with its files at `to` (companion files renamed alike).
fn renamed_entry(m: &ManifestEntry, to: &str) -> Option<ManifestEntry> {
    let from = primary_file(m)?.to_string();
    let old_stem = file_stem(dirmeta::dir_and_name(&from).1).to_string();
    let (dir, new_name) = dirmeta::dir_and_name(to);
    let new_stem = file_stem(new_name);
    let rename = |f: &str| -> String {
        if f.eq_ignore_ascii_case(&from) {
            return to.to_string();
        }
        match dirmeta::dir_and_name(f).1.strip_prefix(old_stem.as_str()) {
            Some(rest) => format!("{dir}/{new_stem}{rest}"),
            None => f.to_string(),
        }
    };
    let mut e = m.clone();
    e.source_filename = e.source_filename.as_deref().map(rename);
    e.metadata_filename = e.metadata_filename.as_deref().map(rename);
    for u in &mut e.units {
        u.file = rename(&u.file);
    }
    Some(e)
}

/// The name a renamed element takes from its new file, following how its old file was named
/// (with or without the extension).
fn rename_target(m: &ManifestEntry, f: &NewFile) -> String {
    let old = primary_file(m).map(|p| dirmeta::dir_and_name(p).1).unwrap_or_default();
    let new = dirmeta::dir_and_name(&f.file).1;
    if decode_name(old) == m.name {
        decode_name(new)
    } else if decode_name(file_stem(old)) == m.name {
        decode_name(file_stem(new))
    } else {
        f.name.clone()
    }
}

/// How alike two elements' main files are (0 to 1).
fn similarity(a: &[(String, String, Vec<u8>)], b: &[(String, String, Vec<u8>)]) -> f64 {
    let (Some(x), Some(y)) = (a.first(), b.first()) else { return 0.0 };
    let r = similar::TextDiff::from_lines(&String::from_utf8_lossy(&x.2), &String::from_utf8_lossy(&y.2)).ratio() as f64;
    (r * 100.0).round() / 100.0
}

/// The files of the element were removed while it is still in the database.
fn files_removed(root: &Path, c: &Compared) -> bool {
    c.files.is_empty() && matches!(c.status, ChangeStatus::DeletedInFiles | ChangeStatus::Conflict) && c.entry.as_ref().is_some_and(|m| srcctl::all_files_missing(root, m))
}

fn empty_manifest(db: &Database, database_path: &str) -> Result<Manifest> {
    let id = db.identity()?;
    Ok(Manifest {
        format: srcctl::FORMAT.into(),
        format_version: srcctl::FORMAT_VERSION,
        generator: format!("domino-mcp {}", env!("CARGO_PKG_VERSION")),
        database: SourceDatabase { database_path: database_path.into(), title: id.title, replica_id: id.replica_id, template_name: id.template_name, inherits_template: id.inherits_template },
        partial: false,
        scope: vec![],
        elements: vec![],
    })
}

fn relative_to_root(root: &Path, p: &str) -> String {
    let path = Path::new(p);
    let rel = if path.is_absolute() { path.strip_prefix(root).map(Path::to_path_buf).unwrap_or_else(|_| path.to_path_buf()) } else { path.to_path_buf() };
    rel.display().to_string().replace('\\', "/").trim_start_matches("./").to_lowercase()
}

fn check_paths(s: &Session, p: &LoadedProject) -> Result<()> {
    for path in [&p.dir, &p.root, &p.manifest_path, &p.state_path] {
        s.config.filesystem.check(path)?;
    }
    Ok(())
}

pub fn status(s: &mut Session, a: StatusArgs) -> Result<SyncResult> {
    sync(s, SyncArgs { project_path: a.project_path, direction: a.direction, conflicts: a.conflicts, delete: None, dry_run: true, include_diffs: a.include_diffs, paths: vec![], decisions: a.decisions })
}

pub fn sync(s: &mut Session, a: SyncArgs) -> Result<SyncResult> {
    let ppath = PathBuf::from(&a.project_path);
    s.config.filesystem.check(&ppath)?;
    let p = load(&ppath)?;
    check_paths(s, &p)?;
    let direction = a.direction.unwrap_or(p.config.sync.direction);
    let conflicts = a.conflicts.unwrap_or(p.config.sync.conflicts);
    let delete = a.delete.unwrap_or(p.config.sync.delete);
    let dry_run = a.dry_run;
    let access = if dry_run { Access::Read } else { Access::Write };
    if !dry_run && !s.config.features.design_writes {
        return Err(DominoError::new(ErrorCode::FeatureDisabled, "project sync writes design elements: enable features.design_writes, or use project_status"));
    }
    let db_path = p.database_path.clone();
    s.with_db(&db_path, access, |s, db| sync_in(s, db, &p, &a, direction, conflicts, delete))
}

#[allow(clippy::too_many_arguments)]
fn sync_in(s: &mut Session, db: &Database, p: &LoadedProject, a: &SyncArgs, direction: Direction, conflicts: ConflictPolicy, delete: bool) -> Result<SyncResult> {
    let dry_run = a.dry_run;
    let id = db.identity()?;
    let manifest = if p.manifest_path.exists() { read_manifest_at(&p.manifest_path)? } else { empty_manifest(db, &p.database_path)? };
    let mut warnings = Vec::new();
    let mut state_file = load_state(&p.state_path);
    let state: HashMap<String, String> = state_file.databases.get(&id.replica_id).map(|d| d.elements.iter().map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default();
    let revisions: HashMap<String, String> = state_file
        .databases
        .get(&id.replica_id)
        .filter(|d| d.generator == generator())
        .map(|d| d.revisions.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
        .unwrap_or_default();
    if state.is_empty() && !manifest.elements.is_empty() && manifest.database.replica_id != id.replica_id {
        warnings.push(format!(
            "first sync of these files with replica {}: the manifest was written for replica {} ({}), so its content hashes are the only common base; elements that differ may show as conflicts",
            id.replica_id, manifest.database.replica_id, manifest.database.database_path
        ));
    }

    // Restrict to changed paths (watch mode), unless the manifest or the project file changed.
    let mut only: Option<HashSet<String>> = None;
    let mut selectors = Vec::new();
    if !a.paths.is_empty() {
        let rels: HashSet<String> = a.paths.iter().map(|x| relative_to_root(&p.root, x)).collect();
        let special = [&p.manifest_path, &p.file].iter().any(|f| a.paths.iter().any(|x| Path::new(x) == f.as_path()));
        if !special {
            for m in &manifest.elements {
                if entry_files(m).iter().any(|f| rels.contains(&f.to_lowercase())) {
                    selectors.push(DesignSelector { design_type: None, name: None, unid: Some(m.unid.clone()), note_id: None });
                }
            }
            only = Some(rels);
        }
    }
    let existing = element::enumerate(db, &[])?;
    tracing::info!("{}: {} design elements; {} in the manifest", p.database_path, existing.len(), manifest.elements.len());
    let tree = Tree { root: &p.root, layout: &p.layout, state: Some(&state), revisions: Some(&revisions), design: Some(&existing) };
    let compared = if only.is_some() && selectors.is_empty() { vec![] } else { srcctl::compare(s, db, &tree, &manifest, &[], &selectors)? };
    let (new_files, ignored_files) = discover(&p.root, &p.layout, &manifest, only.as_ref());
    let cache = dirmeta::Cache::new(&p.root);

    // Decisions, by file (lower case, relative to the source root).
    let mut d_rename: Vec<(String, String)> = Vec::new();
    let mut d_create: HashSet<String> = HashSet::new();
    let mut d_delete: HashSet<String> = HashSet::new();
    let mut d_restore: HashSet<String> = HashSet::new();
    for d in &a.decisions {
        match d {
            Decision::Rename { from, to } => d_rename.push((relative_to_root(&p.root, from), relative_to_root(&p.root, to))),
            Decision::Create { file } => drop(d_create.insert(relative_to_root(&p.root, file))),
            Decision::Delete { file } => drop(d_delete.insert(relative_to_root(&p.root, file))),
            Decision::Restore { file } => drop(d_restore.insert(relative_to_root(&p.root, file))),
        }
    }
    let primary_of = |c: &Compared| c.entry.as_ref().and_then(primary_file).map(str::to_lowercase).unwrap_or_default();

    // Renames: a new file and an element whose files were removed, of one type in one directory.
    let mut pairs: Vec<RenamePair> = Vec::new();
    // (Renames change the database: push and both only.)
    let gone: Vec<usize> = (0..compared.len())
        .filter(|&i| direction != Direction::Pull && compared[i].current.is_some() && files_removed(&p.root, &compared[i]))
        .filter(|&i| !matches!(compared[i].entry.as_ref().map(|m| m.design_type), Some(DesignType::AboutDocument | DesignType::UsingDocument | DesignType::DatabaseIcon)))
        .collect();
    for (k, f) in new_files.iter().enumerate() {
        for &ci in &gone {
            let c = &compared[ci];
            let m = c.entry.as_ref().expect("entry");
            let Some(pf) = primary_file(m) else { continue };
            let (old_dir, old_name) = dirmeta::dir_and_name(pf);
            if m.design_type != f.design_type || !old_dir.eq_ignore_ascii_case(dirmeta::dir_and_name(&f.file).0) {
                continue;
            }
            let Some(entry) = renamed_entry(m, &f.file) else { continue };
            let Ok(files) = read_entry_files_as(&p.root, &entry, &cache, Some(old_name)) else { continue };
            let exact = role_hash(&files) == role_hash(&c.db_files);
            pairs.push(RenamePair { ci, k, similarity: if exact { 1.0 } else { similarity(&files, &c.db_files) }, exact, entry, files });
        }
    }
    let mut renames: HashMap<usize, usize> = HashMap::new(); // new file → pair
    let mut claimed: HashSet<usize> = HashSet::new(); // compared elements renamed
    for (from, to) in &d_rename {
        match pairs.iter().position(|x| new_files[x.k].file.to_lowercase() == *to && primary_of(&compared[x.ci]) == *from) {
            Some(i) if !claimed.contains(&pairs[i].ci) && !renames.contains_key(&pairs[i].k) => {
                claimed.insert(pairs[i].ci);
                renames.insert(pairs[i].k, i);
            }
            _ => warnings.push(format!("rename {from} -> {to} does not apply: it needs a removed file and a new file of the same design type in one directory")),
        }
    }
    // Only renamed (same content), one to one: no need to ask.
    for (i, x) in pairs.iter().enumerate() {
        if !x.exact || renames.contains_key(&x.k) || claimed.contains(&x.ci) || d_create.contains(&new_files[x.k].file.to_lowercase()) {
            continue;
        }
        if pairs.iter().filter(|y| y.exact && (y.k == x.k || y.ci == x.ci)).count() == 1 {
            claimed.insert(x.ci);
            renames.insert(x.k, i);
        }
    }
    let rename_of: HashMap<usize, usize> = renames.values().map(|&i| (pairs[i].ci, i)).collect();
    let mut questions: Vec<Question> = Vec::new();
    let mut held_files: HashSet<usize> = HashSet::new();
    let mut held: HashMap<usize, String> = HashMap::new(); // element → a new file it may be
    for (k, f) in new_files.iter().enumerate() {
        if renames.contains_key(&k) || d_create.contains(&f.file.to_lowercase()) {
            continue;
        }
        let mut cands: Vec<&RenamePair> = pairs.iter().filter(|x| x.k == k && !claimed.contains(&x.ci)).collect();
        if cands.is_empty() {
            continue;
        }
        cands.sort_by(|a, b| b.similarity.partial_cmp(&a.similarity).unwrap_or(std::cmp::Ordering::Equal));
        held_files.insert(k);
        for x in &cands {
            held.entry(x.ci).or_insert_with(|| f.file.clone());
        }
        questions.push(Question {
            kind: "rename_or_create".into(),
            file: f.file.clone(),
            element: None,
            deleted_in: None,
            candidates: cands
                .iter()
                .map(|x| RenameCandidate { file: compared[x.ci].entry.as_ref().and_then(primary_file).unwrap_or_default().to_string(), element: srcctl::element_ref(&compared[x.ci]), similarity: x.similarity })
                .collect(),
        });
    }

    let mut actions: Vec<SyncAction> = Vec::new();
    let mut by_status: BTreeMap<String, usize> = BTreeMap::new();
    let mut plans: Vec<(usize, Act, usize)> = Vec::new();
    for (i, c) in compared.iter().enumerate() {
        *by_status.entry(status_name(c.status)).or_insert(0) += 1;
        let pf = primary_of(c);
        let removed = c.current.is_some() && files_removed(&p.root, c);
        let deleted_db = c.status == ChangeStatus::DeletedInDatabase;
        let mut file = None;
        let (act, reason) = if let Some(&pi) = rename_of.get(&i) {
            file = Some(new_files[pairs[pi].k].file.clone());
            (Act::Rename, Some(format!("renamed from {}", c.entry.as_ref().and_then(primary_file).unwrap_or_default())))
        } else if let Some(nf) = held.get(&i) {
            (Act::Skip, Some(format!("its files were removed and {nf} is new: decide rename or create")))
        } else if (removed || deleted_db) && d_delete.contains(&pf) {
            if removed { (Act::Delete, Some("decision: delete it from the database".into())) } else { (Act::RemoveFiles, Some("decision: remove its files".into())) }
        } else if (removed || deleted_db) && d_restore.contains(&pf) {
            if removed { (Act::Export, Some("decision: restore its files from the database".into())) } else { (Act::Import, Some("decision: re-create it from the files".into())) }
        } else {
            let (act, reason) = plan(c, direction, conflicts, delete);
            if act == Act::Skip && (removed || deleted_db) {
                questions.push(Question {
                    kind: "delete_or_restore".into(),
                    file: c.entry.as_ref().and_then(primary_file).unwrap_or_default().to_string(),
                    element: Some(srcctl::element_ref(c)),
                    deleted_in: Some(if removed { "files" } else { "database" }.into()),
                    candidates: vec![],
                });
            }
            (act, reason)
        };
        if act == Act::None {
            continue;
        }
        let files = if a.include_diffs && matches!(act, Act::Import | Act::Export | Act::Skip) { file_diffs(c, 65536) } else { vec![] };
        plans.push((i, act, actions.len()));
        actions.push(SyncAction {
            element: srcctl::element_ref(c),
            status: if act == Act::Rename { "renamed".into() } else { status_name(c.status) },
            action: act.name().into(),
            reason,
            file,
            outcome: None,
            verified: None,
            compilation: None,
            messages: vec![],
            files,
            snapshot_id: None,
        });
    }

    // New files: created on push unless an element of the same name already exists.
    let mut creates: Vec<(usize, usize)> = Vec::new();
    for (k, f) in new_files.iter().enumerate() {
        if renames.contains_key(&k) {
            continue;
        }
        *by_status.entry("new_file".into()).or_insert(0) += 1;
        let clash = existing.iter().find(|e| {
            (e.design_type == f.design_type && (e.name.eq_ignore_ascii_case(&f.name) || e.aliases.iter().any(|x| x.eq_ignore_ascii_case(&f.name))))
                || matches!(&f.kind, NewKind::Dxl { unid: Some(u), .. } if u.eq_ignore_ascii_case(&e.unid))
        });
        let (act, reason) = if held_files.contains(&k) {
            (Act::Skip, Some("it may be an element whose file was renamed: decide rename or create".to_string()))
        } else if direction == Direction::Pull {
            (Act::Skip, Some("a new file; push to create it".to_string()))
        } else if let Some(e) = clash {
            (Act::Skip, Some(format!("the database already has {} '{}' ({}) that the manifest does not list: pull it first, or rename or remove the file", e.design_type, e.name, e.unid)))
        } else {
            (Act::Import, None)
        };
        if act == Act::Import {
            creates.push((k, actions.len()));
        }
        actions.push(SyncAction {
            element: ElementRef { design_type: f.design_type, name: f.name.clone(), unid: String::new() },
            status: "new_file".into(),
            action: if act == Act::Import { "create".into() } else { act.name().into() },
            reason,
            file: Some(f.file.clone()),
            outcome: None,
            verified: None,
            compilation: None,
            messages: vec![],
            files: vec![],
            snapshot_id: None,
        });
    }
    if !ignored_files.is_empty() {
        warnings.push(format!("{} file(s) in layout directories are not handled (see ignored_files)", ignored_files.len()));
    }

    let mut files_written = Vec::new();
    let mut files_removed = Vec::new();
    // Write what others depend on first: libraries before the code that `Use`s them, shared
    // fields and subforms before forms.
    // LotusScript libraries after the libraries they use.
    let mut libs: HashMap<String, Vec<String>> = HashMap::new();
    for (ci, _, _) in &plans {
        let c = &compared[*ci];
        if let Some(m) = c.entry.as_ref().filter(|m| m.design_type == DesignType::ScriptLibrary) {
            let src = c.files.iter().filter(|(r, ..)| r.starts_with("source:")).map(|(_, _, b)| String::from_utf8_lossy(b).into_owned()).collect::<String>();
            libs.insert(m.name.to_lowercase(), uses(&src));
        }
    }
    for (k, _) in &creates {
        let f = &new_files[*k];
        if f.design_type == DesignType::ScriptLibrary {
            libs.insert(f.name.to_lowercase(), uses(&std::fs::read_to_string(p.root.join(&f.file)).unwrap_or_default()));
        }
    }
    let depths = use_depths(&libs);
    let lib_depth = |t: Option<DesignType>, name: &str| if t == Some(DesignType::ScriptLibrary) { depths.get(&name.to_lowercase()).copied().unwrap_or(0) } else { 0 };
    plans.sort_by_key(|(ci, _, _)| {
        let c = &compared[*ci];
        let t = c.entry.as_ref().map(|m| m.design_type).or(c.current.as_ref().map(|e| e.design_type));
        (import_rank(t), lib_depth(t, &srcctl::element_ref(c).name))
    });
    creates.sort_by_key(|(k, _)| (import_rank(Some(new_files[*k].design_type)), lib_depth(Some(new_files[*k].design_type), &new_files[*k].name)));
    if !dry_run {
        let import_args = ImportSourceArgs {
            database_path: p.database_path.clone(),
            input_dir: p.root.display().to_string(),
            design_types: vec![],
            elements: vec![],
            dry_run: false,
            force: true,
            compile_lotusscript: p.config.sync.compile_lotusscript,
            snapshot: p.config.sync.snapshot,
        };
        let mut to_export: Vec<DesignEntry> = Vec::new();
        let mut drop: HashSet<String> = HashSet::new();
        // Database elements this run deleted (UNIDs, upper case).
        let mut deleted: HashSet<String> = HashSet::new();
        // Expected file hashes of imported elements, to verify after the re-export.
        let mut expected: HashMap<String, (usize, String)> = HashMap::new();
        let mut to_sign: Vec<String> = Vec::new();
        let mut stop = false;
        let mut created_from: HashMap<String, (usize, usize)> = HashMap::new();
        let mut progress = srcctl::Progress::new("importing", plans.iter().filter(|(_, a, _)| matches!(a, Act::Import | Act::Delete | Act::Rename)).count() + creates.len());
        for &(ci, act, ai) in plans.iter() {
            let c = &compared[ci];
            let x = &mut actions[ai];
            if act == Act::Skip {
                continue;
            }
            if matches!(act, Act::Import | Act::Delete | Act::Rename) {
                progress.tick();
            }
            if stop && matches!(act, Act::Import | Act::Delete | Act::Rename) {
                x.outcome = Some("not_attempted".into());
                continue;
            }
            let r: Result<()> = (|| {
                match act {
                    Act::Import => {
                        let r = srcctl::apply(s, db, &import_args, c)?;
                        x.compilation = r.compilation;
                        x.messages.extend(r.messages);
                        x.snapshot_id = r.snapshot_id;
                        expected.insert(r.current.unid.to_uppercase(), (ai, role_hash(&c.files)));
                        to_sign.push(r.current.unid.clone());
                        to_export.push(r.current);
                    }
                    Act::Rename => {
                        let rp = &pairs[rename_of[&ci]];
                        let m = c.entry.as_ref().ok_or_else(|| DominoError::internal("no manifest entry"))?;
                        let cur = c.current.clone().ok_or_else(|| DominoError::internal("no database element"))?;
                        if role_hash(&rp.files) != role_hash(&c.db_files) {
                            let changed = Compared { entry: Some(rp.entry.clone()), current: Some(cur.clone()), status: ChangeStatus::ModifiedInFiles, files: rp.files.clone(), db_files: c.db_files.clone(), problem: None };
                            let r = srcctl::apply(s, db, &import_args, &changed)?;
                            x.compilation = r.compilation;
                            x.messages.extend(r.messages);
                            x.snapshot_id = r.snapshot_id;
                            to_sign.push(cur.unid.clone());
                        }
                        let new_name = rename_target(m, &new_files[rp.k]);
                        let now = reread(db, &cur.unid)?;
                        if new_name != now.name {
                            super::design::rename(
                                s,
                                super::design::RenameArgs {
                                    database_path: p.database_path.clone(),
                                    design_type: None,
                                    name: None,
                                    unid: Some(now.unid.clone()),
                                    note_id: None,
                                    new_name: new_name.clone(),
                                    aliases: None,
                                    expected_revision: None,
                                    snapshot: Some(false),
                                },
                            )?;
                            x.element.name = new_name;
                        }
                        created_from.insert(now.unid.to_uppercase(), (rp.k, ai));
                        to_export.push(now);
                    }
                    Act::Export | Act::Move => to_export.push(c.current.clone().ok_or_else(|| DominoError::internal("no database element"))?),
                    Act::Delete => {
                        let cur = c.current.as_ref().ok_or_else(|| DominoError::internal("no database element"))?;
                        let d = super::design::delete(
                            s,
                            super::design::DeleteArgs {
                                database_path: p.database_path.clone(),
                                design_type: None,
                                name: None,
                                unid: Some(cur.unid.clone()),
                                note_id: None,
                                expected_revision: Some(cur.revision.clone()),
                                snapshot: p.config.sync.snapshot,
                            },
                        )?;
                        x.snapshot_id = d.snapshot_id;
                        deleted.insert(cur.unid.to_uppercase());
                        drop.insert(c.entry.as_ref().map(|m| m.unid.to_uppercase()).unwrap_or_default());
                    }
                    Act::RemoveFiles | Act::Forget => {
                        drop.insert(c.entry.as_ref().map(|m| m.unid.to_uppercase()).unwrap_or_default());
                    }
                    Act::None | Act::Skip => {}
                }
                Ok(())
            })();
            match r {
                Ok(()) => x.outcome = Some("done".into()),
                Err(err) => {
                    stop = matches!(err.code, ErrorCode::OutcomeUnknown | ErrorCode::ServerUnavailable);
                    x.outcome = Some("failed".into());
                    x.messages.push(format!("{}: {}", err.code.as_str(), err.message));
                }
            }
        }
        for (k, ai) in &creates {
            progress.tick();
            let x = &mut actions[*ai];
            if stop {
                x.outcome = Some("not_attempted".into());
                continue;
            }
            match create_new(s, db, p, p.config.sync.compile_lotusscript, &new_files[*k]) {
                Ok((e, messages, compilation)) => {
                    x.outcome = Some("done".into());
                    x.messages.extend(messages);
                    x.compilation = compilation;
                    x.element = ElementRef { design_type: e.design_type, name: e.name.clone(), unid: e.unid.clone() };
                    created_from.insert(e.unid.to_uppercase(), (*k, *ai));
                    to_sign.push(e.unid.clone());
                    to_export.push(e);
                }
                Err(err) => {
                    stop = matches!(err.code, ErrorCode::OutcomeUnknown | ErrorCode::ServerUnavailable);
                    x.outcome = Some("failed".into());
                    x.messages.push(format!("{}: {}", err.code.as_str(), err.message));
                }
            }
        }
        if !to_sign.is_empty() {
            if p.config.sync.sign && s.config.features.signing {
                let r = super::design::sign(
                    s,
                    super::design::SignArgs {
                        database_path: p.database_path.clone(),
                        design_type: None,
                        name: None,
                        unid: None,
                        note_id: None,
                        elements: to_sign.iter().map(|u| DesignSelector { design_type: None, name: None, unid: Some(u.clone()), note_id: None }).collect(),
                        design_types: vec![],
                        expected_revision: None,
                        sign_hotspots: true,
                        dry_run: false,
                        snapshot: Some(false),
                    },
                );
                match r {
                    Ok(r) => {
                        for f in r.failed {
                            warnings.push(format!("could not sign {} '{}': {}", f.design_type, f.name, f.message));
                        }
                    }
                    Err(e) => warnings.push(format!("signing failed: {}", e.message)),
                }
            } else if p.config.sync.sign {
                warnings.push("sync.sign is set but the signing feature is disabled: imported elements are unsigned".into());
            } else {
                warnings.push("imported elements are unsigned (DXL import does not keep signatures); set sync.sign = true or use design_sign where they must run with signer rights".into());
            }
        }
        // Re-read imported elements (names may have changed), then export everything that moved
        // between the sides so the files and the manifest record what the database holds.
        let to_export: Vec<DesignEntry> = to_export.into_iter().map(|e| reread(db, &e.unid).unwrap_or(e)).collect();
        let exported_revisions: HashMap<String, String> = to_export.iter().map(|e| (e.unid.to_uppercase(), e.revision.clone())).collect();
        if !to_export.is_empty() || !drop.is_empty() || !p.manifest_path.exists() {
            // The design as it is now: the enumeration made above, less what this run deleted,
            // with what it imported, created or renamed as re-read (saves a second search).
            let mut design: Vec<DesignEntry> = existing.iter().filter(|e| !deleted.contains(&e.unid.to_uppercase())).cloned().collect();
            let at: HashMap<String, usize> = design.iter().enumerate().map(|(i, d)| (d.unid.to_uppercase(), i)).collect();
            for e in &to_export {
                match at.get(&e.unid.to_uppercase()) {
                    Some(&i) => design[i] = e.clone(),
                    None => design.push(e.clone()),
                }
            }
            let target = ExportTarget { root: &p.root, manifest_path: &p.manifest_path, layout: &p.layout, database_path: &p.config.database.path, keep_database: true, design: Some(&design) };
            let out = export_into(s, db, &target, ExportRequest { chosen: to_export, full: false, prune: false, drop: drop.clone(), partial: Some(false) })?;
            for u in out.result.unreadable {
                match actions.iter_mut().find(|x| x.element.unid.eq_ignore_ascii_case(&u.element.unid) && x.outcome.as_deref() == Some("done")) {
                    Some(x) => {
                        x.outcome = Some("failed".into());
                        x.messages.push(format!("could not export it: {}", u.message));
                    }
                    None => warnings.push(format!("could not export {} '{}': {}", u.element.design_type, u.element.name, u.message)),
                }
            }
            files_written = out.result.files_written;
            files_removed = out.result.files_removed;
            for (unid, (ai, hash)) in &expected {
                if let Some(entry) = out.exported.get(unid) {
                    let ok = entry.content_hash == *hash;
                    actions[*ai].verified = Some(ok);
                    if !ok {
                        actions[*ai].messages.push("the importer normalized part of the element: the files were rewritten with the database's form".into());
                    }
                }
            }
            // New files now live at their layout path: remove the originals if that differs.
            for (unid, (k, ai)) in &created_from {
                let f = &new_files[*k];
                let Some(entry) = out.exported.get(unid) else { continue };
                let now: HashSet<String> = entry_files(entry).iter().map(|x| x.to_lowercase()).collect();
                let mut originals = vec![f.file.clone()];
                if let NewKind::Source { companion: Some(c) } = &f.kind {
                    originals.push(c.clone());
                }
                for o in originals {
                    if !now.contains(&o.to_lowercase()) {
                        if let Ok(path) = safe_join(&p.root, &o) {
                            if std::fs::remove_file(&path).is_ok() {
                                actions[*ai].messages.push(format!("{o} was replaced by {}", entry_files(entry).join(", ")));
                                files_removed.push(o);
                            }
                        }
                    }
                }
            }
            // State: what is now in sync with this database.
            let dbst = state_file.databases.entry(id.replica_id.clone()).or_default();
            dbst.database_path = p.database_path.clone();
            record_unchanged(dbst, &compared);
            for (u, e) in &out.exported {
                dbst.elements.insert(u.clone(), e.content_hash.clone());
                // Singletons are listed under the manifest's UNID; their revision is not cached.
                match exported_revisions.get(u) {
                    Some(r) => dbst.revisions.insert(u.clone(), r.clone()),
                    None => dbst.revisions.remove(u),
                };
            }
            for u in &drop {
                dbst.elements.remove(u);
                dbst.revisions.remove(u);
            }
        } else {
            let dbst = state_file.databases.entry(id.replica_id.clone()).or_default();
            dbst.database_path = p.database_path.clone();
            record_unchanged(dbst, &compared);
        }
        // Drop state of elements the manifest no longer lists.
        if let Ok(m) = read_manifest_at(&p.manifest_path) {
            let listed: HashSet<String> = m.elements.iter().map(|e| e.unid.to_uppercase()).collect();
            if let Some(dbst) = state_file.databases.get_mut(&id.replica_id) {
                dbst.elements.retain(|u, _| listed.contains(u));
                dbst.revisions.retain(|u, _| listed.contains(u));
                dbst.generator = generator();
            }
        }
        save_state(&p.state_path, &state_file)?;
        if stop {
            warnings.push("stopped after a write whose outcome is unknown; the remaining elements were not attempted".into());
        }
    }

    let mut summary: BTreeMap<String, usize> = BTreeMap::new();
    for x in &actions {
        let key = match &x.outcome {
            Some(o) if o != "done" => format!("{}_{o}", x.action),
            _ => x.action.clone(),
        };
        *summary.entry(key).or_insert(0) += 1;
    }
    let design_modified = db.identity().ok().and_then(|i| i.design_modified);
    Ok(SyncResult {
        dry_run,
        project: p.file.display().to_string(),
        database_path: p.database_path.clone(),
        direction,
        conflicts,
        delete,
        summary,
        by_status,
        actions,
        questions,
        ignored_files,
        files_written,
        files_removed,
        design_modified,
        warnings,
    })
}

// ---------------------------------------------------------------------------------------------
// project_init
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InitArgs {
    /// Absolute directory for the project (usually the root of a Git working copy); created
    /// when missing.
    pub project_dir: String,
    /// The database to sync with (local path or `server!!path`).
    pub database_path: String,
    /// Project name (default: the directory name).
    pub name: Option<String>,
    /// Source root relative to the project directory (default `src`).
    pub source_root: Option<String>,
    /// Replace an existing domino-project.toml (default false).
    #[serde(default)]
    pub overwrite: bool,
    /// Export the database's design into the new project (a first pull). Default true.
    #[serde(default = "yes")]
    pub export: bool,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct InitResult {
    pub project_file: String,
    pub source_root: String,
    pub manifest: String,
    /// The first pull, when export=true.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub export: Option<SyncResult>,
    pub next_steps: Vec<String>,
}

pub fn init(s: &mut Session, a: InitArgs) -> Result<InitResult> {
    let dir = PathBuf::from(&a.project_dir);
    s.config.filesystem.check(&dir)?;
    let file = dir.join(PROJECT_FILE);
    if file.exists() && !a.overwrite {
        return Err(DominoError::invalid(format!("{} exists; pass overwrite=true to replace it", file.display())));
    }
    let root = a.source_root.clone().unwrap_or_else(|| "src".into());
    rel_path(&dir, &root, "source_root")?;
    let name = a.name.clone().unwrap_or_else(|| dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "domino-project".into()));
    // Check that the database opens before writing anything.
    s.with_db(&a.database_path, Access::Read, |_, db| db.identity().map(|_| ()))?;
    std::fs::create_dir_all(&dir).map_err(|e| io_err(&dir, e))?;
    std::fs::write(&file, template(&name, &a.database_path, &root)).map_err(|e| io_err(&file, e))?;
    let p = load(&file)?;
    std::fs::create_dir_all(&p.root).map_err(|e| io_err(&p.root, e))?;
    // Git must keep the bytes exactly: line-ending conversion would change every hash.
    let attrs = dir.join(".gitattributes");
    let current = std::fs::read_to_string(&attrs).unwrap_or_default();
    let wanted = gitattributes(&p.config.source.root, &p.config.source.manifest);
    if !current.contains(&wanted) {
        let sep = if current.is_empty() || current.ends_with('\n') { "" } else { "\n" };
        std::fs::write(&attrs, format!("{current}{sep}{wanted}")).map_err(|e| io_err(&attrs, e))?;
    }
    let export = if a.export {
        Some(sync(
            s,
            SyncArgs { project_path: file.display().to_string(), direction: Some(Direction::Pull), conflicts: Some(ConflictPolicy::Database), delete: Some(false), dry_run: false, include_diffs: false, paths: vec![], decisions: vec![] },
        )?)
    } else {
        None
    };
    Ok(InitResult {
        project_file: file.display().to_string(),
        source_root: p.root.display().to_string(),
        manifest: p.manifest_path.display().to_string(),
        export,
        next_steps: vec![
            format!("edit [layout.directories] in {PROJECT_FILE} to choose where each design type lives (sync moves existing files)"),
            "commit domino-project.toml, domino-manifest.json, .gitattributes (it stops line-ending conversion) and the source root; .domino/ ignores itself".into(),
            "domino-mcp project sync --watch pushes file changes to the database as you save".into(),
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_parses_to_designer_layout() {
        let f = parse(&template("CRM", "Domino01/Acme!!apps\\crm.nsf", "src")).unwrap();
        assert_eq!(f.database.path, "Domino01/Acme!!apps\\crm.nsf");
        assert_eq!(f.source.root, "src");
        let l = layout_of(&f.layout).unwrap();
        assert_eq!(l, Layout::prefixed(""));
    }

    #[test]
    fn layout_overrides_and_excludes() {
        let f = parse(
            r#"
            [database]
            path = "a.nsf"
            [layout]
            exclude = ["database_icon"]
            [layout.directories]
            "UI/Forms" = "form"
            "Code" = ["script_library", "javascript_library"]
            "#,
        )
        .unwrap();
        let l = layout_of(&f.layout).unwrap();
        assert_eq!(l.dir(DesignType::Form), Some("UI/Forms"));
        assert_eq!(l.dir(DesignType::ScriptLibrary), Some("Code"));
        assert_eq!(l.dir(DesignType::View), Some("Views"));
        assert_eq!(l.dir(DesignType::DatabaseIcon), None);
        assert_eq!(l.dir(DesignType::ServerJavascriptLibrary), Some("Code/ScriptLibraries"));

        let none = parse("[database]\npath='a.nsf'\n[layout]\npreset='none'\n[layout.directories]\nForms='form'\n").unwrap();
        assert_eq!(layout_of(&none.layout).unwrap().types(), vec![DesignType::Form]);
    }

    #[test]
    fn attributes() {
        assert_eq!(gitattributes("src", "domino-manifest.json").lines().skip(1).collect::<Vec<_>>(), vec!["/src/** -text", "/domino-manifest.json -text"]);
        assert!(gitattributes(".", "m.json").ends_with("* -text\n"));
    }

    #[test]
    fn layout_errors() {
        let bad = |t: &str| layout_of(&parse(&format!("[database]\npath='a'\n[layout]\npreset='none'\n[layout.directories]\n{t}\n")).unwrap().layout).is_err();
        assert!(bad("'../x' = 'form'"));
        assert!(bad("'C:/x' = 'form'"));
        assert!(bad("'.' = 'form'"));
        assert!(bad("'A' = 'form'\n'B' = 'form'"));
        assert!(parse("[database]\npath='a'\n[layout]\nbogus=1\n").is_err());
        assert!(parse("[database]\npath='a'\n[layout.directories]\nA='not_a_type'\n").is_err());
    }

    #[test]
    fn names_and_types() {
        assert_eq!(decode_name("Main%2FTopic"), "Main/Topic");
        assert_eq!(decode_name("50%25"), "50%");
        assert_eq!(decode_name("a%"), "a%");
        assert_eq!(decode_name(&srcctl::encode_name("(All)|x")), "(All)|x");
        let lib = [DesignType::ScriptLibrary, DesignType::JavascriptLibrary, DesignType::ServerJavascriptLibrary];
        assert_eq!(source_type("Utils.lss", &lib), Some((DesignType::ScriptLibrary, "Utils".into())));
        assert_eq!(source_type("x.jss", &lib), Some((DesignType::ServerJavascriptLibrary, "x".into())));
        assert_eq!(source_type("x.css", &lib), None);
        let res = [DesignType::FileResource];
        assert_eq!(source_type("app.css", &res), Some((DesignType::FileResource, "app.css".into())));
        assert_eq!(source_type("logo.png", &[DesignType::ImageResource, DesignType::FileResource]), Some((DesignType::ImageResource, "logo.png".into())));
        assert_eq!(source_type("cc.xsp", &[DesignType::CustomControl]), Some((DesignType::CustomControl, "cc.xsp".into())));
    }

    fn compared(status: ChangeStatus, current: bool) -> Compared {
        let e = DesignEntry {
            name: "F".into(),
            aliases: vec![],
            design_type: DesignType::Form,
            note_id: "1".into(),
            unid: "U".into(),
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
        Compared { entry: None, current: current.then_some(e), status, files: vec![("dxl".into(), "Forms/F.dxl".into(), vec![1])], db_files: vec![("dxl".into(), "Forms/F.dxl".into(), vec![2])], problem: None }
    }

    #[test]
    fn libraries_follow_their_uses() {
        assert_eq!(uses("Option Public\nUse \"lsResources\"\n  use \"Other\" ' x\nDim a"), vec!["lsresources", "other"]);
        let libs: HashMap<String, Vec<String>> = HashMap::from([
            ("a".into(), vec!["b".into()]),
            ("b".into(), vec!["c".into(), "external".into()]),
            ("c".into(), vec![]),
            ("x".into(), vec!["y".into()]),
            ("y".into(), vec!["x".into()]),
        ]);
        let d = use_depths(&libs);
        assert_eq!((d["a"], d["b"], d["c"]), (2, 1, 0));
        assert!(d.contains_key("x") && d.contains_key("y"));
    }

    #[test]
    fn planning() {
        use ChangeStatus::*;
        use ConflictPolicy as C;
        use Direction::*;
        let act = |st, cur, d, c, del| plan(&compared(st, cur), d, c, del).0;
        assert!(act(ModifiedInFiles, true, Push, C::Skip, false) == Act::Import);
        assert!(act(ModifiedInFiles, true, Pull, C::Skip, false) == Act::Skip);
        assert!(act(ModifiedInFiles, true, Pull, C::Database, false) == Act::Export);
        assert!(act(ModifiedInDatabase, true, Push, C::Skip, false) == Act::Skip);
        assert!(act(ModifiedInDatabase, true, Push, C::Files, false) == Act::Import);
        assert!(act(ModifiedInDatabase, true, Both, C::Skip, false) == Act::Export);
        assert!(act(OnlyInDatabase, true, Push, C::Files, true) == Act::Skip, "push never deletes elements the files never had");
        assert!(act(DeletedInFiles, true, Push, C::Skip, false) == Act::Skip);
        assert!(act(DeletedInFiles, true, Push, C::Skip, true) == Act::Delete);
        assert!(act(DeletedInFiles, false, Push, C::Skip, false) == Act::Forget);
        assert!(act(DeletedInDatabase, false, Pull, C::Skip, true) == Act::RemoveFiles);
        assert!(act(DeletedInDatabase, false, Push, C::Files, false) == Act::Import);
        assert!(act(Conflict, true, Both, C::Skip, false) == Act::Skip);
        assert!(act(Conflict, true, Push, C::Database, false) == Act::Export);
        assert!(act(Unchanged, true, Push, C::Skip, false) == Act::None);
    }
}
