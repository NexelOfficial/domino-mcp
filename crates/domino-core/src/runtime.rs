//! Discovery, loading and initialization of the installed Notes/Domino runtime.
//!
//! The runtime library is resolved only from trusted absolute locations (an explicit
//! override, absolute PATH entries, the installation registry key on Windows, or the default
//! installation directories); the current working directory is never searched. The library's
//! machine architecture is checked from its file header before it is loaded so that a 32-bit
//! runtime yields a clear diagnostic instead of a loader error.

use std::ffi::CString;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use domino_sys::NotesApi;
use serde::Serialize;

use crate::error::{DominoError, ErrorCode, Result};

static API: OnceLock<NotesApi> = OnceLock::new();
static LOADED_FROM: OnceLock<PathBuf> = OnceLock::new();

/// Returns the loaded C API. Only valid after [`load`] succeeded; native wrappers are never
/// constructed before that, so this cannot fail in practice.
#[inline]
pub fn api() -> &'static NotesApi {
    API.get().expect("Notes runtime library not loaded")
}

/// Returns the loaded C API if [`load`] succeeded.
pub fn try_api() -> Option<&'static NotesApi> {
    API.get()
}

/// Optional overrides for unusual installations. None are needed on a configured workstation.
#[derive(Debug, Clone, Default)]
pub struct RuntimeOptions {
    /// Directory containing the runtime library (nnotes.dll / libnotes.so).
    pub library_dir: Option<PathBuf>,
    /// Alternative notes.ini, passed to NotesInitExtended as `=<path>`.
    pub notes_ini: Option<PathBuf>,
    /// Extra NotesInitExtended arguments.
    pub init_args: Vec<String>,
    /// File holding the password of the configured Notes ID, for machines where nobody can answer
    /// a password prompt.
    pub password_file: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LocationSource {
    Configured,
    Environment,
    Path,
    Registry,
    DefaultInstallDir,
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct RuntimeLocation {
    pub library_path: PathBuf,
    pub program_dir: PathBuf,
    pub source: LocationSource,
}

/// Machine architecture of a binary as read from its file header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BinaryArch {
    X86_64,
    X86,
    Aarch64,
    Other(u16),
}

impl BinaryArch {
    pub fn current() -> BinaryArch {
        if cfg!(target_arch = "x86_64") {
            BinaryArch::X86_64
        } else if cfg!(target_arch = "x86") {
            BinaryArch::X86
        } else if cfg!(target_arch = "aarch64") {
            BinaryArch::Aarch64
        } else {
            BinaryArch::Other(0)
        }
    }
    pub fn name(self) -> String {
        match self {
            BinaryArch::X86_64 => "x86_64".into(),
            BinaryArch::X86 => "x86".into(),
            BinaryArch::Aarch64 => "aarch64".into(),
            BinaryArch::Other(m) => format!("unknown(0x{m:04X})"),
        }
    }
}

/// Reads the machine type from a PE (Windows) or ELF (Linux) file header.
pub fn binary_arch(path: &Path) -> std::io::Result<BinaryArch> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path)?;
    let mut head = [0u8; 64];
    f.read_exact(&mut head)?;
    if &head[0..2] == b"MZ" {
        let pe_off = u32::from_le_bytes([head[0x3c], head[0x3d], head[0x3e], head[0x3f]]) as u64;
        f.seek(SeekFrom::Start(pe_off))?;
        let mut pe = [0u8; 6];
        f.read_exact(&mut pe)?;
        if &pe[0..4] != b"PE\0\0" {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "not a PE image"));
        }
        let machine = u16::from_le_bytes([pe[4], pe[5]]);
        return Ok(match machine {
            0x8664 => BinaryArch::X86_64,
            0x014c => BinaryArch::X86,
            0xAA64 => BinaryArch::Aarch64,
            m => BinaryArch::Other(m),
        });
    }
    if &head[0..4] == b"\x7fELF" {
        let machine = u16::from_le_bytes([head[18], head[19]]);
        return Ok(match machine {
            62 => BinaryArch::X86_64,
            3 => BinaryArch::X86,
            183 => BinaryArch::Aarch64,
            m => BinaryArch::Other(m),
        });
    }
    Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "unrecognized binary format"))
}

/// Locates the runtime library without loading it.
pub fn discover(opts: &RuntimeOptions) -> Result<RuntimeLocation> {
    let lib = domino_sys::RUNTIME_LIBRARY_NAME;
    let mut tried: Vec<String> = Vec::new();

    let mut check = |dir: &Path, source: LocationSource| -> Option<RuntimeLocation> {
        if !dir.is_absolute() {
            tried.push(format!("{} (ignored: not absolute)", dir.display()));
            return None;
        }
        let candidate = dir.join(lib);
        if candidate.is_file() {
            Some(RuntimeLocation { library_path: candidate, program_dir: dir.to_path_buf(), source })
        } else {
            tried.push(dir.display().to_string());
            None
        }
    };

    if let Some(dir) = &opts.library_dir {
        return check(dir, LocationSource::Configured).ok_or_else(|| {
            DominoError::new(
                ErrorCode::RuntimeNotFound,
                format!("{lib} not found in configured library directory {}", dir.display()),
            )
        });
    }
    if let Some(dir) = std::env::var_os("DOMINO_MCP_NOTES_DIR") {
        let dir = PathBuf::from(dir);
        return check(&dir, LocationSource::Environment).ok_or_else(|| {
            DominoError::new(
                ErrorCode::RuntimeNotFound,
                format!("{lib} not found in DOMINO_MCP_NOTES_DIR={}", dir.display()),
            )
        });
    }
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            if dir.as_os_str().is_empty() {
                continue;
            }
            if let Some(loc) = check(&dir, LocationSource::Path) {
                return Ok(loc);
            }
        }
    }
    #[cfg(windows)]
    for dir in registry_program_dirs() {
        if let Some(loc) = check(&dir, LocationSource::Registry) {
            return Ok(loc);
        }
    }
    for dir in default_install_dirs() {
        if let Some(loc) = check(&dir, LocationSource::DefaultInstallDir) {
            return Ok(loc);
        }
    }
    Err(DominoError::new(
        ErrorCode::RuntimeNotFound,
        format!(
            "{lib} was not found. Add the Notes program directory to PATH, or set DOMINO_MCP_NOTES_DIR \
             or [domino].install_dir. Searched: {}",
            tried.join("; ")
        ),
    ))
}

fn default_install_dirs() -> Vec<PathBuf> {
    if cfg!(windows) {
        let mut v = Vec::new();
        for var in ["ProgramFiles", "ProgramW6432"] {
            if let Some(pf) = std::env::var_os(var) {
                let pf = PathBuf::from(pf);
                v.push(pf.join("HCL").join("Notes"));
                v.push(pf.join("HCL").join("Domino"));
            }
        }
        v
    } else {
        vec![
            PathBuf::from("/opt/hcl/domino/notes/latest/linux"),
            PathBuf::from("/opt/ibm/domino/notes/latest/linux"),
        ]
    }
}

#[cfg(windows)]
fn registry_program_dirs() -> Vec<PathBuf> {
    // HCL Notes and Domino installers record the program directory under these keys.
    let mut out = Vec::new();
    for key in [r"SOFTWARE\Lotus\Notes", r"SOFTWARE\Lotus\Domino"] {
        if let Some(p) = win::read_hklm_string(key, "Path") {
            out.push(PathBuf::from(p.trim_end_matches('\\').to_string() + "\\"));
        }
    }
    out
}

/// Loads the runtime library and resolves all C API symbols. Safe to call once per process.
pub fn load(loc: &RuntimeLocation) -> Result<&'static NotesApi> {
    if let Some(api) = API.get() {
        return Ok(api);
    }
    let arch = binary_arch(&loc.library_path).map_err(|e| {
        DominoError::new(
            ErrorCode::RuntimeNotFound,
            format!("cannot read {}: {e}", loc.library_path.display()),
        )
    })?;
    let ours = BinaryArch::current();
    if arch != ours {
        return Err(DominoError::new(
            ErrorCode::IncompatibleRuntimeArchitecture,
            format!(
                "{} is a {} binary but domino-mcp is a {} executable; install a matching Notes/Domino \
                 runtime or use a {} build of domino-mcp",
                loc.library_path.display(),
                arch.name(),
                ours.name(),
                arch.name()
            ),
        ));
    }

    let library = open_library(loc)?;
    // SAFETY: from_library only resolves symbols; it does not call into the library.
    let api = unsafe { NotesApi::from_library(library) }.map_err(|e| {
        DominoError::new(ErrorCode::RuntimeInitializationFailed, format!("symbol resolution failed: {e}"))
    })?;
    let _ = LOADED_FROM.set(loc.library_path.clone());
    Ok(API.get_or_init(|| api))
}

#[cfg(windows)]
fn open_library(loc: &RuntimeLocation) -> Result<libloading::Library> {
    use libloading::os::windows::{LOAD_WITH_ALTERED_SEARCH_PATH, Library};
    // Let the runtime's own later LoadLibrary calls (e.g. XML/DXL support) find sibling DLLs in
    // the program directory even when it is not on PATH. This affects only this process.
    win::set_dll_directory(&loc.program_dir);
    // SAFETY: loading the vendor runtime by absolute path; its DllMain is trusted vendor code.
    let lib = unsafe { Library::load_with_flags(&loc.library_path, LOAD_WITH_ALTERED_SEARCH_PATH) }
        .map_err(|e| {
            DominoError::new(
                ErrorCode::RuntimeInitializationFailed,
                format!(
                    "failed to load {}: {e}. A dependent library may be missing; check that the Notes \
                     installation is complete",
                    loc.library_path.display()
                ),
            )
        })?;
    Ok(lib.into())
}

#[cfg(unix)]
fn open_library(loc: &RuntimeLocation) -> Result<libloading::Library> {
    // SAFETY: loading the vendor runtime by absolute path.
    unsafe { libloading::Library::new(&loc.library_path) }.map_err(|e| {
        DominoError::new(
            ErrorCode::RuntimeInitializationFailed,
            format!(
                "failed to load {}: {e}. Ensure LD_LIBRARY_PATH includes the Domino program directory",
                loc.library_path.display()
            ),
        )
    })
}

/// The program directory, and the directories below it that hold the runtime's message files on
/// Unix. The installer names those after its locale: `res/C`, `res/C.UTF-8`, `res/en_US`.
#[cfg(unix)]
fn resource_dirs(program_dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(program_dir.join("res"))
        .map(|entries| entries.flatten().map(|e| e.path()).filter(|d| d.join("strings.res").is_file()).collect())
        .unwrap_or_default();
    found.sort();
    found.insert(0, program_dir.to_path_buf());
    found
}

/// Restarts this program with the environment a Unix Domino runtime needs, when it is missing:
/// the program directory in `LD_LIBRARY_PATH` (read by the dynamic loader only at process
/// start) and `Notes_ExecDirectory`, and the message files (`strings.res`) on `PATH`. Domino's
/// own start script sets the same variables. Does nothing when no runtime is found: startup
/// reports that.
#[cfg(target_os = "linux")]
pub fn ensure_environment(opts: &RuntimeOptions) -> Result<()> {
    use std::os::unix::process::CommandExt;
    let failed = |e: String| {
        DominoError::new(ErrorCode::RuntimeInitializationFailed, format!("cannot prepare the Domino environment: {e}"))
    };
    /// The variable with `dirs` in front, or None when it already contains them all.
    fn extended(var: &str, dirs: &[PathBuf]) -> Option<std::result::Result<std::ffi::OsString, std::env::JoinPathsError>> {
        let current = std::env::var_os(var).unwrap_or_default();
        let have: Vec<PathBuf> = std::env::split_paths(&current).filter(|d| !d.as_os_str().is_empty()).collect();
        let missing: Vec<PathBuf> = dirs.iter().filter(|d| !have.contains(d)).cloned().collect();
        (!missing.is_empty()).then(|| std::env::join_paths(missing.into_iter().chain(have)))
    }
    let Ok(loc) = discover(opts) else { return Ok(()) };
    let mut changes: Vec<(&str, std::ffi::OsString)> = Vec::new();
    for (var, dirs) in [("LD_LIBRARY_PATH", vec![loc.program_dir.clone()]), ("PATH", resource_dirs(&loc.program_dir))] {
        if let Some(value) = extended(var, &dirs) {
            changes.push((var, value.map_err(|e| failed(e.to_string()))?));
        }
    }
    if std::env::var_os("Notes_ExecDirectory").is_none() {
        changes.push(("Notes_ExecDirectory", loc.program_dir.clone().into_os_string()));
    }
    if changes.is_empty() {
        return Ok(());
    }
    let exe = std::env::current_exe().map_err(|e| failed(e.to_string()))?;
    // Only returns when the restart failed.
    Err(failed(std::process::Command::new(exe).args(std::env::args_os().skip(1)).envs(changes).exec().to_string()))
}

/// A Unix runtime without its message files does not fail to start: it waits forever.
#[cfg(unix)]
fn check_message_files(program_dir: &Path) -> Result<()> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    if resource_dirs(program_dir).into_iter().chain(std::env::split_paths(&path)).any(|d| d.join("strings.res").is_file()) {
        return Ok(());
    }
    Err(DominoError::new(
        ErrorCode::RuntimeInitializationFailed,
        format!(
            "strings.res was not found below {}/res or on PATH; the Domino installation is incomplete",
            program_dir.display()
        ),
    ))
}

/// Information gathered right after initialization.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct RuntimeInfo {
    pub library_path: PathBuf,
    pub program_dir: PathBuf,
    pub location_source: LocationSource,
    pub data_dir: Option<String>,
    pub notes_ini: Option<String>,
    pub version: Option<RuntimeVersion>,
    pub identity: Option<String>,
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct RuntimeVersion {
    /// Version string as reported by the runtime library's version resource.
    pub display: String,
    pub major: u32,
    pub minor: u32,
    pub maintenance: u32,
    pub build: u32,
}

impl RuntimeVersion {
    /// True when the runtime is at least `major.minor.maintenance`.
    pub fn at_least(&self, major: u32, minor: u32, maintenance: u32) -> bool {
        (self.major, self.minor, self.maintenance) >= (major, minor, maintenance)
    }
}

/// Reads the runtime library version without initializing it.
pub fn library_version(path: &Path) -> Option<RuntimeVersion> {
    #[cfg(windows)]
    {
        win::file_version(path)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        None
    }
}

/// Calls `NotesInitExtended`. Must run on the thread that will own all native resources.
pub fn initialize(opts: &RuntimeOptions, loc: &RuntimeLocation) -> Result<()> {
    #[cfg(unix)]
    check_message_files(&loc.program_dir)?;
    let api = api();
    let exe = std::env::current_exe().unwrap_or_else(|_| loc.program_dir.join("domino-mcp"));
    let mut args: Vec<CString> = Vec::new();
    args.push(path_cstring(&exe)?);
    if let Some(ini) = &opts.notes_ini {
        if !ini.is_file() {
            return Err(DominoError::new(
                ErrorCode::RuntimeInitializationFailed,
                format!("configured notes.ini {} does not exist", ini.display()),
            ));
        }
        // Documented NotesInitExtended convention: "=<path to notes.ini>".
        let mut s = String::from("=");
        s.push_str(&ini.display().to_string());
        args.push(CString::new(s).map_err(|_| DominoError::invalid("notes.ini path contains NUL"))?);
    }
    for a in &opts.init_args {
        args.push(CString::new(a.as_str()).map_err(|_| DominoError::invalid("init argument contains NUL"))?);
    }
    let mut argv: Vec<*mut std::os::raw::c_char> = args.iter().map(|a| a.as_ptr() as *mut _).collect();
    argv.push(std::ptr::null_mut());
    // SAFETY: argv is a NULL-terminated array of NUL-terminated strings that outlives the call.
    let status = unsafe { api.NotesInitExtended((argv.len() - 1) as i32, argv.as_mut_ptr()) };
    if status != 0 {
        let mut err = DominoError::native(status, "NotesInitExtended failed");
        if err.code == ErrorCode::NativeApiError {
            err.code = ErrorCode::RuntimeInitializationFailed;
        }
        return Err(err);
    }
    Ok(())
}

/// Reads the ID password from its file: the first line, without the line ending. On Unix the
/// file must be closed to other users, as SSH requires for private keys.
fn read_password(path: &Path) -> Result<String> {
    let failed = |why: String| {
        DominoError::new(ErrorCode::AuthenticationRequired, format!("password_file {}: {why}", path.display()))
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(path).map_err(|e| failed(e.to_string()))?.permissions().mode();
        if mode & 0o077 != 0 {
            return Err(failed("other users can access it; run chmod 600 on it".into()));
        }
    }
    let text = std::fs::read_to_string(path).map_err(|e| failed(e.to_string()))?;
    let password = text.lines().next().unwrap_or_default();
    if password.is_empty() {
        return Err(failed("the first line is empty".into()));
    }
    Ok(password.to_string())
}

/// Unlocks the ID named by `KeyFilename` in notes.ini with the password from `password_file`
/// (`SECKFMSwitchToIDFile`). notes.ini is not changed. Does nothing without a password file.
pub fn unlock_id(opts: &RuntimeOptions) -> Result<()> {
    let Some(file) = &opts.password_file else { return Ok(()) };
    let password = read_password(file)?;
    let id = environment_string("KeyFilename").ok_or_else(|| {
        DominoError::new(ErrorCode::AuthenticationRequired, "password_file is set, but notes.ini has no KeyFilename")
    })?;
    // KeyFilename may be relative to the data directory.
    let id = match data_directory() {
        Some(data) if !Path::new(&id).is_absolute() => Path::new(&data).join(&id).display().to_string(),
        _ => id,
    };
    let mut id_z = crate::lmbcs::to_lmbcs_z(&id);
    let mut password_z = crate::lmbcs::to_lmbcs_z(&password);
    let mut user = vec![0u8; domino_sys::MAXUSERNAME as usize + 1];
    // SAFETY: NUL-terminated inputs and an output buffer of the size passed with it.
    let status = unsafe {
        api().SECKFMSwitchToIDFile(
            id_z.as_mut_ptr() as *mut _,
            password_z.as_mut_ptr() as *mut _,
            user.as_mut_ptr() as *mut _,
            domino_sys::MAXUSERNAME as u16,
            domino_sys::fKFM_switchid_DontSetEnvVar as _,
            std::ptr::null_mut(),
        )
    };
    password_z.fill(0);
    crate::error::check(status, || format!("cannot open the Notes ID {id} with password_file"))
}

/// Calls `NotesTerm`. Call only after every native resource has been released.
pub fn terminate() {
    if let Some(api) = try_api() {
        // SAFETY: called once, after all handles were closed, on the initializing thread.
        unsafe { api.NotesTerm() };
    }
}

fn path_cstring(p: &Path) -> Result<CString> {
    CString::new(p.display().to_string()).map_err(|_| DominoError::invalid("path contains NUL"))
}

/// Native description of a STATUS via `OSLoadString`, converted from LMBCS.
pub fn status_message(status: u16) -> Option<String> {
    let api = try_api()?;
    let code = domino_sys::err(status);
    if code == 0 {
        return None;
    }
    let mut buf = [0u8; 512];
    // SAFETY: buffer length passed matches the buffer; a NULL module selects the Notes strings.
    // HMODULE is a pointer on Windows and an integer on Linux.
    let len = unsafe { api.OSLoadString(0 as _, code, buf.as_mut_ptr() as *mut _, (buf.len() - 1) as u16) };
    if len == 0 {
        return None;
    }
    let msg = crate::lmbcs::from_lmbcs(&buf[..len as usize]);
    if msg.trim().is_empty() { None } else { Some(msg) }
}

/// The Notes data directory as reported by `OSGetDataDirectory`.
pub fn data_directory() -> Option<String> {
    let api = try_api()?;
    let mut buf = vec![0u8; domino_sys::MAXPATH as usize + 1];
    // SAFETY: buffer of MAXPATH+1 bytes as required by OSGetDataDirectory.
    let len = unsafe { api.OSGetDataDirectory(buf.as_mut_ptr() as *mut _) };
    if len == 0 {
        return None;
    }
    Some(crate::lmbcs::from_lmbcs(&buf[..len as usize]))
}

/// Reads a notes.ini variable via `OSGetEnvironmentString`. Only for non-sensitive settings.
pub fn environment_string(name: &str) -> Option<String> {
    let api = try_api()?;
    let cname = crate::lmbcs::to_lmbcs_z(name);
    let mut buf = vec![0u8; domino_sys::MAXENVVALUE as usize + 1];
    // SAFETY: NUL-terminated name and correctly sized output buffer.
    let found = unsafe {
        api.OSGetEnvironmentString(cname.as_ptr() as *const _, buf.as_mut_ptr() as *mut _, domino_sys::MAXENVVALUE as u16)
    };
    if found == 0 {
        return None;
    }
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    Some(crate::lmbcs::from_lmbcs(&buf[..end]))
}

/// Path of the loaded runtime library, if loaded.
pub fn loaded_library_path() -> Option<&'static Path> {
    LOADED_FROM.get().map(|p| p.as_path())
}

#[cfg(windows)]
mod win {
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    use super::RuntimeVersion;
    use windows_sys::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FIXEDFILEINFO, VerQueryValueW};
    use windows_sys::Win32::System::LibraryLoader::SetDllDirectoryW;
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};

    fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    pub fn set_dll_directory(dir: &Path) {
        let w = wide(dir.as_os_str());
        // SAFETY: NUL-terminated wide string.
        unsafe { SetDllDirectoryW(w.as_ptr()) };
    }

    pub fn read_hklm_string(key: &str, value: &str) -> Option<String> {
        let k = wide(std::ffi::OsStr::new(key));
        let v = wide(std::ffi::OsStr::new(value));
        let mut buf = vec![0u16; 1024];
        let mut size: u32 = (buf.len() * 2) as u32;
        // SAFETY: buffers are valid and size is in bytes as RegGetValueW requires.
        let rc = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                k.as_ptr(),
                v.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buf.as_mut_ptr() as *mut _,
                &mut size,
            )
        };
        if rc != 0 {
            return None;
        }
        let len = (size as usize / 2).saturating_sub(1);
        Some(String::from_utf16_lossy(&buf[..len.min(buf.len())]))
    }

    pub fn file_version(path: &Path) -> Option<RuntimeVersion> {
        let w = wide(path.as_os_str());
        let mut handle = 0u32;
        // SAFETY: valid wide path; sizes come from the API.
        unsafe {
            let size = GetFileVersionInfoSizeW(w.as_ptr(), &mut handle);
            if size == 0 {
                return None;
            }
            let mut data = vec![0u8; size as usize];
            if GetFileVersionInfoW(w.as_ptr(), 0, size, data.as_mut_ptr() as *mut _) == 0 {
                return None;
            }
            let mut ptr: *mut std::ffi::c_void = std::ptr::null_mut();
            let mut len = 0u32;
            let root = wide(std::ffi::OsStr::new("\\"));
            if VerQueryValueW(data.as_ptr() as *const _, root.as_ptr(), &mut ptr, &mut len) == 0
                || len < std::mem::size_of::<VS_FIXEDFILEINFO>() as u32
            {
                return None;
            }
            let info = &*(ptr as *const VS_FIXEDFILEINFO);
            let major = info.dwFileVersionMS >> 16;
            let minor_raw = info.dwFileVersionMS & 0xffff;
            let third = info.dwFileVersionLS >> 16;
            let build = info.dwFileVersionLS & 0xffff;
            // Notes encodes e.g. 14.5.1 as 14.5.100.x and 12.0.2 as 12.0.200.x.
            let maintenance = if third >= 100 { third / 100 } else { third };
            Some(RuntimeVersion {
                display: format!("{major}.{minor_raw}.{third}.{build}"),
                major,
                minor: minor_raw,
                maintenance,
                build,
            })
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn password_file() {
        let path = std::env::temp_dir().join(format!("domino-mcp-password-{}", std::process::id()));
        let write = |text: &str, mode: u32| {
            std::fs::write(&path, text).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        write("ge heim\r\nsecond line\n", 0o600);
        assert_eq!(read_password(&path).unwrap(), "ge heim");
        write("geheim", 0o640);
        assert!(read_password(&path).unwrap_err().message.contains("chmod 600"));
        write("\n", 0o600);
        assert!(read_password(&path).is_err());
        std::fs::remove_file(&path).unwrap();
        assert!(read_password(&path).is_err());
    }

    #[test]
    fn message_files_of_any_locale() {
        let dir = std::env::temp_dir().join(format!("domino-mcp-res-{}", std::process::id()));
        assert_eq!(resource_dirs(&dir), [dir.clone()]);
        for locale in ["empty", "C.UTF-8", "C"] {
            std::fs::create_dir_all(dir.join("res").join(locale)).unwrap();
        }
        for locale in ["C.UTF-8", "C"] {
            std::fs::write(dir.join("res").join(locale).join("strings.res"), "").unwrap();
        }
        assert_eq!(resource_dirs(&dir), [dir.clone(), dir.join("res/C"), dir.join("res/C.UTF-8")]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
