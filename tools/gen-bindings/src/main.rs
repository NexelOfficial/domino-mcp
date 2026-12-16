//! Generates `crates/domino-sys/src/bindings/<target>.rs` from the HCL C API Toolkit headers.
//!
//! The Toolkit headers are licensed HCL material and are not part of this repository.
//! Place them in `third_party/hcl-domino-capi/include` (or pass `--include <dir>`), then run:
//!
//! ```text
//! cargo run -p gen-bindings -- --target x86_64-pc-windows-msvc
//! cargo run -p gen-bindings -- --target x86_64-unknown-linux-gnu --sysroot <linux-sysroot>
//! ```
//!
//! The generated bindings use bindgen's dynamic-loading mode: every C API function becomes
//! a symbol resolved at runtime through `libloading`, so no import library is needed at link
//! time, and functions missing from an older runtime are reported instead of failing to load.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

/// Headers included by the generated wrapper, in dependency order.
const HEADERS: &[&str] = &[
    "global.h",
    "globerr.h",
    "names.h",
    "nsf.h",
    "nsfdata.h",
    "nsfdb.h",
    "nsfnote.h",
    "nsfsearc.h",
    "nsferr.h",
    "nsfobjec.h",
    "nsfstr.h",
    "nsfmime.h",
    "nif.h",
    "nifcoll.h",
    "niferr.h",
    "osmem.h",
    "osmisc.h",
    "osfile.h",
    "osenv.h",
    "ostime.h",
    "oserr.h",
    "misc.h",
    "miscerr.h",
    "intl.h",
    "kfm.h",
    "secerr.h",
    "bsafeerr.h",
    "idtable.h",
    "acl.h",
    "xml.h",
    "xmlerr.h",
    "ods.h",
    "odstypes.h",
    "odserr.h",
    "editods.h",
    "editdflt.h",
    "easycd.h",
    "pool.h",
    "colorods.h",
    "fontid.h",
    "stdnames.h",
    "textlist.h",
    "ft.h",
    "fterr.h",
    "design.h",
    "agents.h",
    "agntserr.h",
    "dbmisc.h",
    "dbmiscods.h",
    "queryods.h",
    "vmods.h",
    "viewfmt.h",
    "mimeods.h",
    "rsrcods.h",
    "actods.h",
    "foldman.h",
    "neterr.h",
    "clerr.h",
    "version_ext.h",
];

struct TargetConfig {
    file_name: &'static str,
    clang_target: &'static str,
    defines: &'static [&'static str],
}

fn target_config(target: &str) -> Result<TargetConfig> {
    Ok(match target {
        // Defines follow the HCL C API "Building Windows Applications" guidance for 64-bit
        // Windows: W32/W64/ND64/_AMD64_ (NT is implied by W32 in global.h).
        "x86_64-pc-windows-msvc" => TargetConfig {
            file_name: "windows_x86_64.rs",
            clang_target: "x86_64-pc-windows-msvc",
            defines: &["W32", "W64", "ND64", "_AMD64_", "NT"],
        },
        // Defines follow the 64-bit Linux C API sample makefiles.
        "x86_64-unknown-linux-gnu" => TargetConfig {
            file_name: "linux_x86_64.rs",
            clang_target: "x86_64-unknown-linux-gnu",
            defines: &[
                "UNIX",
                "LINUX",
                "LINUX86",
                "LINUX64",
                "LINUX86_64",
                "W",
                "W32",
                "ND64",
                "NDUNIX64",
                "LONGIS64BIT",
                "HANDLE_IS_32BITS",
                "GCC3",
                "GCC4",
                "_REENTRANT",
                "PTHREAD_KERNEL",
                "USE_THREADSAFE_INTERFACES",
                "_POSIX_THREAD_SAFE_FUNCTIONS",
                "HAS_IOCP",
                "HAS_BOOL",
                "HAS_DLOPEN",
                "USE_PTHREAD_INTERFACES",
                "LARGE64_FILES",
                "_LARGEFILE_SOURCE",
                "_LARGEFILE64_SOURCE",
                "PRODUCTION_VERSION",
            ],
        },
        other => bail!("unsupported target {other}"),
    })
}

fn main() -> Result<()> {
    let workspace = strip_verbatim(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize()?);
    let mut include = workspace.join("third_party/hcl-domino-capi/include");
    let mut target = String::from("x86_64-pc-windows-msvc");
    let mut sysroot: Option<PathBuf> = None;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--include" => include = PathBuf::from(args.next().context("--include needs a value")?),
            "--target" => target = args.next().context("--target needs a value")?,
            "--sysroot" => sysroot = Some(PathBuf::from(args.next().context("--sysroot needs a value")?)),
            other => bail!("unknown argument {other}"),
        }
    }

    let include = strip_verbatim(&include.canonicalize().context("include directory not found")?);
    let cfg = target_config(&target)?;
    if !include.join("global.h").is_file() {
        bail!("C API Toolkit headers not found in {} (global.h missing)", include.display());
    }

    let wrapper: String = HEADERS.iter().map(|h| format!("#include \"{h}\"\n")).collect();

    let mut clang_args = vec![
        "-x".to_string(),
        "c".to_string(),
        format!("--target={}", cfg.clang_target),
        format!("-I{}", include.display()),
        "-Wno-pragma-pack".to_string(),
        "-Wno-ignored-attributes".to_string(),
        "-Wno-microsoft-enum-forward-reference".to_string(),
    ];
    if let Some(sysroot) = &sysroot {
        clang_args.push(format!("--sysroot={}", sysroot.display()));
    }
    clang_args.extend(cfg.defines.iter().map(|d| format!("-D{d}")));

    // bindgen's regex engine is built without case-insensitivity support, so match the
    // last two components of the include directory rather than the full (drive-letter) path.
    let include_re = include_dir_regex(&include);

    let bindings = bindgen::Builder::default()
        .header_contents("domino_wrapper.h", &wrapper)
        .clang_args(&clang_args)
        .allowlist_file(&include_re)
        .dynamic_library_name("NotesApi")
        .dynamic_link_require_all(false)
        .default_enum_style(bindgen::EnumVariation::Consts)
        .size_t_is_usize(true)
        .layout_tests(true)
        .derive_default(true)
        .derive_debug(true)
        .derive_copy(true)
        .generate_comments(false)
        .merge_extern_blocks(true)
        .sort_semantically(true)
        .prepend_enum_name(false)
        .raw_line(format!(
            "// Generated by tools/gen-bindings from the HCL Domino C API Toolkit headers\n\
             // (NOTES_VERSION_STRING_REL_NUM as found in version_ext.h) for target {}.\n\
             // Do not edit by hand: regenerate with `cargo run -p gen-bindings -- --target {}`.",
            cfg.clang_target, target
        ))
        .generate()
        .context("bindgen failed")?;

    let out = workspace.join("crates/domino-sys/src/bindings").join(cfg.file_name);
    bindings.write_to_file(&out)?;
    eprintln!("wrote {}", out.display());
    Ok(())
}

/// Removes the Windows verbatim prefix (`\\?\`) that `canonicalize` adds; clang does not use it.
fn strip_verbatim(path: &Path) -> PathBuf {
    let s = path.display().to_string();
    PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s))
}

/// Builds a regex matching header files directly inside the include directory, keyed on the
/// directory's last two path components and tolerant of either path separator.
fn include_dir_regex(path: &Path) -> String {
    let comps: Vec<String> = path
        .components()
        .rev()
        .take(2)
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    let escape = |s: &str| {
        let mut out = String::new();
        for c in s.chars() {
            if "^$.|?*+()[]{}\\".contains(c) {
                out.push('\\');
            }
            out.push(c);
        }
        out
    };
    let mut re = String::from(".*");
    for comp in comps.iter().rev() {
        re.push_str(r"[\\/]");
        re.push_str(&escape(comp));
    }
    re.push_str(r"[\\/][^\\/]+\.h");
    re
}
