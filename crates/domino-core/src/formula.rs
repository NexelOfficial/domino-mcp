//! Formula language: compilation (`NSFFormulaCompile`), decompilation and the side-effect
//! policy for formulas evaluated as search or selection expressions.

use std::sync::OnceLock;

use domino_sys::DHANDLE;
use regex::Regex;
use serde::Serialize;

use crate::error::{DominoError, ErrorCode, Result, check};
use crate::lmbcs::{from_lmbcs, to_lmbcs};
use crate::memory::DBlock;
use crate::runtime::api;

/// A compiled formula buffer (freed with `OSMemFree`).
pub struct CompiledFormula {
    block: DBlock,
    len: u16,
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct FormulaCompileError {
    pub message: String,
    pub native_status: u16,
    /// 1-based line of the error.
    pub line: u32,
    /// 1-based column of the error within its line.
    pub column: u32,
    /// 0-based offset of the error from the start of the formula (as reported natively).
    pub offset: u16,
    pub length: u16,
}

impl CompiledFormula {
    pub fn handle(&self) -> DHANDLE {
        self.block.handle()
    }

    pub fn len(&self) -> u16 {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn bytes(&self) -> Vec<u8> {
        self.block.with_bytes(self.len as usize, |b| b.to_vec())
    }
}

/// Compiles formula text. Syntax errors return `Err(Ok(details))`; other failures `Err(Err)`.
pub fn compile(text: &str) -> std::result::Result<CompiledFormula, std::result::Result<FormulaCompileError, DominoError>> {
    let src = to_lmbcs(text);
    let len = u16::try_from(src.len()).map_err(|_| Err(DominoError::invalid("formula is longer than 64 KB")))?;
    let mut h: DHANDLE = 0;
    let mut flen = 0u16;
    let (mut cerr, mut line, mut col, mut off, mut elen) = (0u16, 0u16, 0u16, 0u16, 0u16);
    // SAFETY: buffer and length match; output pointers are valid.
    let st = unsafe {
        api().NSFFormulaCompile(
            std::ptr::null_mut(),
            0,
            src.as_ptr() as *const _,
            len,
            &mut h,
            &mut flen,
            &mut cerr,
            &mut line,
            &mut col,
            &mut off,
            &mut elen,
        )
    };
    if st != 0 {
        if cerr != 0 {
            let message = crate::runtime::status_message(cerr).unwrap_or_else(|| format!("formula error {cerr}"));
            // NSFFormulaCompile reports 0-based lines and columns (verified on 14.5.1).
            return Err(Ok(FormulaCompileError { message, native_status: domino_sys::err(cerr), line: u32::from(line) + 1, column: u32::from(col) + 1, offset: off, length: elen }));
        }
        return Err(Err(DominoError::native(st, "cannot compile formula")));
    }
    // SAFETY: the compiled formula handle is owned by the returned DBlock.
    match unsafe { DBlock::from_raw(h) } {
        Some(block) => Ok(CompiledFormula { block, len: flen }),
        None => Err(Err(DominoError::internal("NSFFormulaCompile returned no formula"))),
    }
}

/// Compiles and converts syntax errors into an INVALID_PARAMETER error with details.
pub fn compile_checked(text: &str) -> Result<CompiledFormula> {
    compile(text).map_err(|e| match e {
        Ok(d) => DominoError::new(
            ErrorCode::InvalidParameter,
            format!("formula syntax error at line {}, column {}: {}", d.line, d.column, d.message),
        )
        .with_details(serde_json::to_value(&d).unwrap_or_default()),
        Err(e) => e,
    })
}

/// Decompiles a compiled formula buffer (`NSFFormulaDecompile`).
pub fn decompile(compiled: &[u8], selection: bool) -> Result<String> {
    if compiled.is_empty() {
        return Ok(String::new());
    }
    let mut buf = compiled.to_vec();
    let mut h: DHANDLE = 0;
    let mut len = 0u16;
    // SAFETY: buffer holds a compiled formula; the text handle is freed by DBlock.
    check(unsafe { api().NSFFormulaDecompile(buf.as_mut_ptr() as *mut _, selection as i32, &mut h, &mut len) }, || {
        "cannot decompile formula".into()
    })?;
    let Some(block) = (unsafe { DBlock::from_raw(h) }) else { return Ok(String::new()) };
    Ok(block.with_bytes(len as usize, from_lmbcs))
}

/// @functions and keywords that change data, run commands, interact with the user, or expose
/// local configuration. Formulas containing them are refused where a formula is evaluated as a
/// search or selection expression.
const DENIED_FUNCTIONS: &[&str] = &[
    "SetField", "SetDocField", "SetProfileField", "DeleteField", "DeleteDocument", "UndeleteDocument",
    "MailSend", "Command", "PostedCommand", "DbCommand", "DialogBox", "Prompt", "PickList",
    "Environment", "SetEnvironment", "ConfigFile", "RefreshECL", "URLOpen", "URLGetHeader",
    "ToolsRunMacro", "DDEInitiate", "DDEExecute", "DDEPoke", "DDETerminate", "SetTargetFrame",
    "SetViewInfo", "UpdateFormulaContext", "AddToFolder", "DocLock", "SetHTTPHeader", "Locale",
    "OpenInNewWindow", "Certificate", "MailDbName", "Execute", "Shell", "SetPortalRoot",
];

fn strip_literals(text: &str) -> String {
    // Removes "..." (with \" escapes) and {...} string literals and REM comments.
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                while let Some(d) = chars.next() {
                    if d == '\\' {
                        chars.next();
                    } else if d == '"' {
                        break;
                    }
                }
                out.push_str("\"\"");
            }
            '{' => {
                for d in chars.by_ref() {
                    if d == '}' {
                        break;
                    }
                }
                out.push_str("\"\"");
            }
            _ => out.push(c),
        }
    }
    out
}

/// Refuses formulas with side effects or configuration access.
pub fn check_side_effects(text: &str) -> Result<()> {
    static FUNC: OnceLock<Regex> = OnceLock::new();
    static ASSIGN: OnceLock<Regex> = OnceLock::new();
    let func = FUNC.get_or_init(|| {
        let alts = DENIED_FUNCTIONS.join("|");
        Regex::new(&format!(r"(?i)@({alts})\b")).expect("valid regex")
    });
    let assign = ASSIGN.get_or_init(|| Regex::new(r"(?i)\b(FIELD|ENVIRONMENT)\s+[\w$.]+\s*:=").expect("valid regex"));
    let code = strip_literals(text);
    if let Some(m) = func.find(&code) {
        return Err(DominoError::invalid(format!(
            "formula uses {} which can change data, run commands or read local configuration; it is not allowed in a \
             search expression",
            m.as_str()
        )));
    }
    if let Some(m) = assign.find(&code) {
        return Err(DominoError::invalid(format!(
            "formula assigns with '{}', which is not allowed in a search expression",
            m.as_str().trim_end_matches(":=").trim()
        )));
    }
    Ok(())
}

/// Prepares a selection formula: refuses side effects and prefixes `SELECT` when missing.
pub fn selection_formula(text: &str) -> Result<String> {
    let t = text.trim();
    if t.is_empty() {
        return Err(DominoError::invalid("formula is empty"));
    }
    check_side_effects(t)?;
    let starts_with_select = t.len() >= 6 && t[..6].eq_ignore_ascii_case("SELECT");
    Ok(if starts_with_select { t.to_string() } else { format!("SELECT {t}") })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn denies_side_effects() {
        assert!(check_side_effects("@SetField(\"x\"; 1)").is_err());
        assert!(check_side_effects("@setfield(\"x\"; 1)").is_err());
        assert!(check_side_effects("FIELD Status := \"x\"; @True").is_err());
        assert!(check_side_effects("@MailSend").is_err());
        assert!(check_side_effects("@Environment(\"Directory\")").is_err());
        assert!(check_side_effects("@Command([FileSave])").is_err());
    }

    #[test]
    fn allows_plain_selection() {
        assert!(check_side_effects("Form = \"Memo\" & Subject = \"@SetField inside text\"").is_ok());
        assert!(check_side_effects("Form = {@MailSend}").is_ok());
        assert!(check_side_effects("@Contains(Subject; \"x\") & @Created > [01/01/2024]").is_ok());
        assert!(check_side_effects("@IsAvailable(SetFieldX)").is_ok());
        assert!(check_side_effects("@DbLookup(\"\":\"NoCache\"; \"\"; \"v\"; \"k\"; 2) = \"a\"").is_ok());
    }

    #[test]
    fn select_prefix() {
        assert_eq!(selection_formula("Form = \"A\"").unwrap(), "SELECT Form = \"A\"");
        assert_eq!(selection_formula("select @All").unwrap(), "select @All");
        assert!(selection_formula("  ").is_err());
    }
}
