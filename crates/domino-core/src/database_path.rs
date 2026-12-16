//! Parsing and validation of the external `database_path` syntax.
//!
//! External syntax: `[server!!]file`, e.g. `apps/crm.nsf`, `Domino01/Company!!apps/crm.nsf`.
//! `!!` is only the external separator; the native network path is always built with
//! `OSPathNetConstruct`. Remote file paths are relative to the server's data directory and
//! are never resolved against the local filesystem.

use serde::Serialize;

use crate::error::{DominoError, Result};

/// Maximum native path length (`MAXPATH` from names.h, including the terminator).
pub const MAX_NATIVE_PATH: usize = 256;
/// Maximum server name length (`MAXUSERNAME` from names.h).
pub const MAX_SERVER_NAME: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct DatabasePath {
    /// The path exactly as supplied by the caller.
    pub requested: String,
    /// Domino server name, `None` for local databases.
    pub server: Option<String>,
    /// File path: relative to the data directory (local or remote), or absolute (local only).
    pub file: String,
}

impl DatabasePath {
    pub fn parse(input: &str) -> Result<Self> {
        let requested = input.to_string();
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err(DominoError::invalid("database_path must not be empty"));
        }
        if trimmed.chars().any(|c| c.is_control()) {
            return Err(DominoError::invalid("database_path must not contain control characters"));
        }
        let parts: Vec<&str> = trimmed.split("!!").collect();
        let (server, file) = match parts.as_slice() {
            [file] => (None, *file),
            [server, file] => {
                let server = server.trim();
                if server.is_empty() {
                    return Err(DominoError::invalid(
                        "database_path has an empty server name before '!!'; omit '!!' for local databases",
                    ));
                }
                if server.len() > MAX_SERVER_NAME - 1 {
                    return Err(DominoError::invalid("server name is too long"));
                }
                (Some(server.to_string()), *file)
            }
            _ => return Err(DominoError::invalid("database_path may contain at most one '!!' separator")),
        };
        let file = file.trim();
        if file.is_empty() {
            return Err(DominoError::invalid("database_path has an empty file path"));
        }
        if server.is_some() && is_absolute_local(file) {
            return Err(DominoError::invalid(
                "remote database paths are relative to the server data directory; drive letters and \
                 leading slashes are not allowed after '!!'",
            ));
        }
        if file.split(['/', '\\']).any(|seg| seg == "..") {
            return Err(DominoError::invalid("'..' segments are not allowed in database paths"));
        }
        let p = DatabasePath { requested, server, file: file.to_string() };
        // Reject paths that cannot fit the native buffer instead of truncating them.
        if p.estimated_native_len() >= MAX_NATIVE_PATH {
            return Err(DominoError::invalid(format!(
                "database path is too long for the native API (limit {} bytes)",
                MAX_NATIVE_PATH - 1
            )));
        }
        Ok(p)
    }

    pub fn is_remote(&self) -> bool {
        self.server.is_some()
    }

    /// Upper bound of the native network path length (`server!!file` plus terminator).
    fn estimated_native_len(&self) -> usize {
        self.server.as_ref().map(|s| s.len() + 2).unwrap_or(0) + self.file.len()
    }

    /// Normalized cache key: server name abbreviated and lowercased, separators unified, file
    /// path lowercased. Different replicas on different servers never share a key.
    pub fn cache_key(&self) -> String {
        let file = normalize_file(&self.file);
        match &self.server {
            Some(s) => format!("{}!!{}", abbreviate_name(s).to_lowercase(), file),
            None => file,
        }
    }

    /// The canonical external form (`server!!file` or `file`).
    pub fn display(&self) -> String {
        match &self.server {
            Some(s) => format!("{s}!!{}", self.file),
            None => self.file.clone(),
        }
    }
}

fn is_absolute_local(file: &str) -> bool {
    let b = file.as_bytes();
    file.starts_with('/') || file.starts_with('\\') || (b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic())
}

fn normalize_file(file: &str) -> String {
    let unified = file.replace('\\', "/");
    let mut out = String::with_capacity(unified.len());
    let mut prev_slash = false;
    for c in unified.chars() {
        if c == '/' {
            if prev_slash {
                continue;
            }
            prev_slash = true;
        } else {
            prev_slash = false;
        }
        out.push(c);
    }
    let out = out.strip_prefix("./").unwrap_or(&out).to_string();
    out.to_lowercase()
}

/// Converts `CN=Server/OU=Unit/O=Org` to `Server/Unit/Org`; abbreviated names pass through.
pub fn abbreviate_name(name: &str) -> String {
    name.split('/')
        .map(|part| {
            let p = part.trim();
            match p.find('=') {
                Some(i) if p[..i].chars().all(|c| c.is_ascii_alphabetic()) && i <= 2 => p[i + 1..].to_string(),
                _ => p.to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_paths() {
        let p = DatabasePath::parse("apps/crm.nsf").unwrap();
        assert_eq!(p.server, None);
        assert_eq!(p.file, "apps/crm.nsf");
        assert_eq!(p.cache_key(), "apps/crm.nsf");
        let p = DatabasePath::parse(r"C:\HCL\Notes\Data\apps\crm.nsf").unwrap();
        assert_eq!(p.cache_key(), "c:/hcl/notes/data/apps/crm.nsf");
    }

    #[test]
    fn remote_paths() {
        let p = DatabasePath::parse("Domino01/Company!!apps/crm.nsf").unwrap();
        assert_eq!(p.server.as_deref(), Some("Domino01/Company"));
        assert_eq!(p.file, "apps/crm.nsf");
        let q = DatabasePath::parse("CN=Domino01/O=Company!!apps\\CRM.nsf").unwrap();
        assert_eq!(p.cache_key(), q.cache_key());
    }

    #[test]
    fn local_and_remote_same_file_differ() {
        let a = DatabasePath::parse("crm.nsf").unwrap();
        let b = DatabasePath::parse("Domino01!!crm.nsf").unwrap();
        assert_ne!(a.cache_key(), b.cache_key());
    }

    #[test]
    fn rejects_malformed() {
        assert!(DatabasePath::parse("").is_err());
        assert!(DatabasePath::parse("!!crm.nsf").is_err());
        assert!(DatabasePath::parse("srv!!").is_err());
        assert!(DatabasePath::parse("a!!b!!c.nsf").is_err());
        assert!(DatabasePath::parse("srv!!C:\\x.nsf").is_err());
        assert!(DatabasePath::parse("srv!!/x.nsf").is_err());
        assert!(DatabasePath::parse("../x.nsf").is_err());
        assert!(DatabasePath::parse("x\u{0}.nsf").is_err());
        assert!(DatabasePath::parse(&"a".repeat(300)).is_err());
    }

    #[test]
    fn abbreviates() {
        assert_eq!(abbreviate_name("CN=Domino01/OU=Dev/O=Company"), "Domino01/Dev/Company");
        assert_eq!(abbreviate_name("Domino01/Company"), "Domino01/Company");
    }
}
