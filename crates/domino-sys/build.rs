//! Fails early, with instructions, when no generated bindings exist for the target.

use std::path::Path;

fn main() {
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let (file, target) = match (os.as_str(), arch.as_str()) {
        ("windows", "x86_64") => ("windows_x86_64.rs", "x86_64-pc-windows-msvc"),
        ("linux", "x86_64") => ("linux_x86_64.rs", "x86_64-unknown-linux-gnu"),
        _ => return, // lib.rs reports unsupported targets.
    };
    let path = Path::new("src/bindings").join(file);
    println!("cargo:rerun-if-changed={}", path.display());
    if !path.is_file() {
        let sysroot = if os == "linux" { " --sysroot <linux sysroot>" } else { "" };
        panic!(
            "no C API bindings for {target}: {} is missing. Place the HCL C API Toolkit headers in \
             third_party/hcl-domino-capi/include and run `cargo run -p gen-bindings -- --target {target}{sysroot}` \
             (see third_party/README.md)",
            path.display()
        );
    }
}
