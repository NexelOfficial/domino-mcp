//! Native LotusScript compilation (`NSFNoteLSCompileExt`).

use std::ffi::c_void;

use serde::Serialize;

use super::element::DesignEntry;
use super::DesignType;
use crate::database::Database;
use crate::error::DominoError;
use crate::lmbcs::from_lmbcs_z;
use crate::note::Note;
use crate::runtime::api;

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Diagnostic {
    /// 1-based line within `location` (the source unit when it could be determined, otherwise
    /// the LotusScript module as reported by the compiler).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    /// Line within the whole LotusScript module, when `line` was mapped onto a source unit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub module_line: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<u32>,
    pub message: String,
    /// Module or file name reported by the compiler, or the source unit id.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CompileState {
    /// Compiled successfully by the native compiler.
    Compiled,
    /// The native compiler reported errors.
    Failed,
    /// The element has code of this kind but no native compiler exists for it.
    Unsupported,
    /// Nothing to compile.
    NotApplicable,
    /// Compilation was not requested.
    NotRequested,
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct LsCompileResult {
    pub status: CompileState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub native_status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub native_message: Option<String>,
    /// The compiler reports the first error of each module only.
    pub diagnostics: Vec<Diagnostic>,
}

struct Ctx {
    diags: Vec<Diagnostic>,
}

unsafe extern "C" fn err_cb(info: *const domino_sys::LSCOMPILE_ERR_INFO, ctx: *mut c_void) -> domino_sys::STATUS {
    // SAFETY: `ctx` is the Ctx passed to NSFNoteLSCompileExt; `info` is valid for the call.
    let (ctx, info) = unsafe { (&mut *(ctx as *mut Ctx), &*info) };
    let text = |p: *const std::os::raw::c_char| {
        if p.is_null() {
            None
        } else {
            // SAFETY: NUL-terminated LMBCS strings owned by the compiler for the callback.
            Some(from_lmbcs_z(unsafe { std::ffi::CStr::from_ptr(p) }.to_bytes())).filter(|s| !s.is_empty())
        }
    };
    ctx.diags.push(Diagnostic {
        line: (info.Line != 0).then_some(info.Line as u32),
        module_line: None,
        column: None,
        message: text(info.pErrText).unwrap_or_else(|| "LotusScript compile error".into()),
        location: text(info.pErrFile),
    });
    0
}

/// True when the note carries LotusScript source the native compiler handles.
pub fn has_lotusscript(note: &Note, e: &DesignEntry) -> bool {
    if e.design_type == DesignType::Agent {
        return e.language.as_deref() == Some("lotusscript");
    }
    note.items().iter().any(|i| {
        let n = i.name.to_ascii_lowercase();
        n.contains("script") && !n.contains("javascript") && !n.ends_with("_o")
    })
}

/// Compiles all LotusScript in the open note (in memory; the caller decides whether to save).
pub fn lotusscript(db: &Database, note: &Note) -> LsCompileResult {
    let mut ctx = Ctx { diags: Vec::new() };
    // SAFETY: valid handles; callback context outlives the call.
    let st = unsafe { api().NSFNoteLSCompileExt(db.handle(), note.handle(), 0, Some(err_cb), &mut ctx as *mut Ctx as *mut c_void) };
    if st == 0 && ctx.diags.is_empty() {
        return LsCompileResult { status: CompileState::Compiled, native_status: None, native_message: None, diagnostics: vec![] };
    }
    let native = (st != 0).then(|| DominoError::native(st, "LotusScript compilation failed"));
    LsCompileResult {
        status: CompileState::Failed,
        native_status: native.as_ref().and_then(|e| e.native_status),
        native_message: native.and_then(|e| e.native_message),
        diagnostics: ctx.diags,
    }
}
