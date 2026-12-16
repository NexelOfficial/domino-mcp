//! Design recovery snapshots.
//!
//! A snapshot is a directory under `snapshots.directory` holding one raw-format DXL file per
//! design element (every item, rich text as base64 item data) plus `manifest.json`. Restoring
//! re-imports those files with the native DXL importer, replacing the element with the same
//! UNID or re-creating it if it was deleted. Snapshots cover design notes only; they are not
//! a transactional rollback across several notes.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::element::DesignEntry;
use super::DesignType;
use crate::config::SnapshotConfig;
use crate::database::Database;
use crate::dxl::{ExportFormat, Exporter};
use crate::error::{DominoError, ErrorCode, Result};
use crate::note::{Note, NoteRef};
use crate::util::parse_note_id;

pub const FORMAT_VERSION: u32 = 1;
const SNAPSHOT_LIMIT: usize = 512 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SnapshotElement {
    pub name: String,
    pub aliases: Vec<String>,
    pub design_type: DesignType,
    pub unid: String,
    pub note_id: String,
    pub revision: String,
    pub file: String,
    pub sha256: String,
    pub bytes: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Manifest {
    pub format_version: u32,
    pub id: String,
    pub created: String,
    pub database_path: String,
    pub replica_id: String,
    pub reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub elements: Vec<SnapshotElement>,
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let d = Sha256::digest(bytes);
    d.iter().map(|b| format!("{b:02x}")).collect()
}

fn new_id() -> String {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let seed = format!("{}-{}-{}", now.as_nanos(), std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed));
    let stamp = crate::time::unix_to_compact(now.as_secs());
    format!("{}{:03}Z-{}", stamp.trim_end_matches('Z'), now.subsec_millis(), &sha256_hex(seed.as_bytes())[..6])
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

pub struct Store<'a> {
    cfg: &'a SnapshotConfig,
}

impl<'a> Store<'a> {
    pub fn new(cfg: &'a SnapshotConfig) -> Self {
        Self { cfg }
    }

    fn dir(&self, id: &str) -> Result<PathBuf> {
        if !valid_id(id) {
            return Err(DominoError::invalid(format!("invalid snapshot id '{id}'")));
        }
        Ok(self.cfg.directory.join(id))
    }

    /// Captures the given design elements. Each element is exported in raw DXL format.
    pub fn create(&self, db: &Database, database_path: &str, elements: &[DesignEntry], reason: &str, label: Option<String>) -> Result<Manifest> {
        if elements.is_empty() {
            return Err(DominoError::invalid("nothing to snapshot"));
        }
        let id = new_id();
        let dir = self.dir(&id)?;
        std::fs::create_dir_all(&dir).map_err(|e| io_err(&dir, e))?;
        let exporter = Exporter::new(ExportFormat::Raw, SNAPSHOT_LIMIT)?;
        let mut out = Vec::new();
        for e in elements {
            let nid = parse_note_id(&e.note_id).ok_or_else(|| DominoError::internal("bad note id"))?;
            let note = Note::open(db, &NoteRef::Id(nid), domino_sys::OPEN_RAW_MIME)?;
            let dxl = exporter.export_note(&note)?;
            let file = format!("{}.dxl", e.unid);
            let path = dir.join(&file);
            std::fs::write(&path, dxl.as_bytes()).map_err(|err| io_err(&path, err))?;
            out.push(SnapshotElement {
                name: e.name.clone(),
                aliases: e.aliases.clone(),
                design_type: e.design_type,
                unid: e.unid.clone(),
                note_id: e.note_id.clone(),
                revision: note.revision(),
                file,
                sha256: sha256_hex(dxl.as_bytes()),
                bytes: dxl.len(),
            });
        }
        let manifest = Manifest {
            format_version: FORMAT_VERSION,
            id: id.clone(),
            created: crate::time::now_iso(),
            database_path: database_path.to_string(),
            replica_id: db.info().map(|i| i.replica_id).unwrap_or_default(),
            reason: reason.to_string(),
            label,
            elements: out,
        };
        let path = dir.join("manifest.json");
        let json = serde_json::to_vec_pretty(&manifest).map_err(|e| DominoError::internal(e.to_string()))?;
        std::fs::write(&path, json).map_err(|e| io_err(&path, e))?;
        Ok(manifest)
    }

    pub fn load(&self, id: &str) -> Result<Manifest> {
        let path = self.dir(id)?.join("manifest.json");
        let bytes = std::fs::read(&path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                DominoError::new(ErrorCode::InvalidParameter, format!("snapshot '{id}' not found"))
            } else {
                io_err(&path, e)
            }
        })?;
        let m: Manifest = serde_json::from_slice(&bytes).map_err(|e| DominoError::internal(format!("corrupt snapshot manifest: {e}")))?;
        if m.format_version != FORMAT_VERSION {
            return Err(DominoError::unsupported(format!("snapshot format version {} is not supported", m.format_version)));
        }
        Ok(m)
    }

    /// Reads one element's DXL and checks it against the manifest hash.
    pub fn read_element(&self, m: &Manifest, e: &SnapshotElement) -> Result<Vec<u8>> {
        if !e.file.ends_with(".dxl") || e.file.contains(['/', '\\']) || e.file.contains("..") {
            return Err(DominoError::internal("corrupt snapshot manifest: bad file name"));
        }
        let path = self.dir(&m.id)?.join(&e.file);
        let bytes = std::fs::read(&path).map_err(|err| io_err(&path, err))?;
        if sha256_hex(&bytes) != e.sha256 {
            return Err(DominoError::new(ErrorCode::InvalidDxl, format!("snapshot file {} does not match its recorded hash", e.file)));
        }
        Ok(bytes)
    }

    /// Lists snapshots, newest first, optionally for one database.
    pub fn list(&self, database_path: Option<&str>) -> Vec<Manifest> {
        let Ok(rd) = std::fs::read_dir(&self.cfg.directory) else { return Vec::new() };
        let mut out: Vec<Manifest> = rd
            .flatten()
            .filter_map(|d| d.file_name().to_str().map(str::to_string))
            .filter_map(|id| self.load(&id).ok())
            .filter(|m| database_path.is_none_or(|p| m.database_path.eq_ignore_ascii_case(p)))
            .collect();
        out.sort_by(|a, b| b.id.cmp(&a.id));
        out
    }

    pub fn directory(&self) -> &Path {
        &self.cfg.directory
    }
}

fn io_err(path: &Path, e: std::io::Error) -> DominoError {
    DominoError::new(ErrorCode::InternalError, format!("cannot access snapshot file {}: {e}", path.display()))
}
