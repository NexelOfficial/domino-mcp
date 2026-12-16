# Third-party material

## HCL C API Toolkit (`hcl-domino-capi/`, not committed)

The HCL Notes/Domino C API Toolkit is licensed HCL material. It is not part of this repository
and is not redistributed: `.gitignore` excludes `third_party/hcl-domino-capi/`.

You need the Toolkit only to regenerate the raw bindings in
`crates/domino-sys/src/bindings/`. Building and running domino-mcp needs neither the Toolkit
nor an import library. The bindings load the installed Notes or Domino runtime
(`nnotes.dll` / `libnotes.so`) at run time.

Layout expected by `tools/gen-bindings`:

```text
third_party/hcl-domino-capi/
  include/   Toolkit headers (global.h, nsfdb.h, ...): input of gen-bindings
  lib/       Toolkit import libraries (notes.lib, libnotes.so, ...): not used by the build
```

Regenerate the bindings after updating the Toolkit or adding a header to `HEADERS` in
`tools/gen-bindings/src/main.rs`. This needs LLVM/libclang (set `LIBCLANG_PATH` if it is not
found):

```text
cargo run -p gen-bindings -- --target x86_64-pc-windows-msvc
cargo run -p gen-bindings -- --target x86_64-unknown-linux-gnu --sysroot <linux sysroot>
```

The generated files contain declarations (function signatures, constants and structure layouts)
derived from the Toolkit headers. Check that your Toolkit license allows you to publish them
before you publish this repository.
