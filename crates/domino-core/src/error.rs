//! Typed errors carrying the original native `STATUS` where one exists.

use serde::Serialize;

use crate::runtime;

/// Error categories exposed to MCP clients and CLI users.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorCode {
    RuntimeNotFound,
    RuntimeInitializationFailed,
    IncompatibleRuntimeArchitecture,
    AuthenticationRequired,
    DatabaseNotFound,
    DatabaseAlreadyExists,
    ServerUnavailable,
    AccessDenied,
    DesignNotFound,
    DocumentNotFound,
    ItemNotFound,
    AmbiguousDesignName,
    InvalidParameter,
    InvalidDxl,
    CompilationFailed,
    QueryTimeout,
    RevisionConflict,
    UnsupportedCapability,
    RemoteOperationUnsupported,
    NativeApiError,
    OutcomeUnknown,
    FeatureDisabled,
    ResponseTooLarge,
    InternalError,
}

impl ErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            ErrorCode::RuntimeNotFound => "RUNTIME_NOT_FOUND",
            ErrorCode::RuntimeInitializationFailed => "RUNTIME_INITIALIZATION_FAILED",
            ErrorCode::IncompatibleRuntimeArchitecture => "INCOMPATIBLE_RUNTIME_ARCHITECTURE",
            ErrorCode::AuthenticationRequired => "AUTHENTICATION_REQUIRED",
            ErrorCode::DatabaseNotFound => "DATABASE_NOT_FOUND",
            ErrorCode::DatabaseAlreadyExists => "DATABASE_ALREADY_EXISTS",
            ErrorCode::ServerUnavailable => "SERVER_UNAVAILABLE",
            ErrorCode::AccessDenied => "ACCESS_DENIED",
            ErrorCode::DesignNotFound => "DESIGN_NOT_FOUND",
            ErrorCode::DocumentNotFound => "DOCUMENT_NOT_FOUND",
            ErrorCode::ItemNotFound => "ITEM_NOT_FOUND",
            ErrorCode::AmbiguousDesignName => "AMBIGUOUS_DESIGN_NAME",
            ErrorCode::InvalidParameter => "INVALID_PARAMETER",
            ErrorCode::InvalidDxl => "INVALID_DXL",
            ErrorCode::CompilationFailed => "COMPILATION_FAILED",
            ErrorCode::QueryTimeout => "QUERY_TIMEOUT",
            ErrorCode::RevisionConflict => "REVISION_CONFLICT",
            ErrorCode::UnsupportedCapability => "UNSUPPORTED_CAPABILITY",
            ErrorCode::RemoteOperationUnsupported => "REMOTE_OPERATION_UNSUPPORTED",
            ErrorCode::NativeApiError => "NATIVE_API_ERROR",
            ErrorCode::OutcomeUnknown => "OUTCOME_UNKNOWN",
            ErrorCode::FeatureDisabled => "FEATURE_DISABLED",
            ErrorCode::ResponseTooLarge => "RESPONSE_TOO_LARGE",
            ErrorCode::InternalError => "INTERNAL_ERROR",
        }
    }
}

impl std::fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// An error from a Domino operation.
#[derive(Debug, Clone, Serialize, thiserror::Error, schemars::JsonSchema)]
#[error("{code}: {message}")]
pub struct DominoError {
    pub code: ErrorCode,
    pub message: String,
    /// The raw native STATUS value (flag bits included), only when the error came from the C API.
    pub native_status: Option<u16>,
    /// The runtime's own description of `native_status`, from `OSLoadString`.
    pub native_message: Option<String>,
    pub retryable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<serde_json::Value>,
}

pub type Result<T, E = DominoError> = std::result::Result<T, E>;

impl DominoError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self { code, message: message.into(), native_status: None, native_message: None, retryable: false, details: None }
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::InvalidParameter, message)
    }

    pub fn unsupported(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::UnsupportedCapability, message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::InternalError, message)
    }

    pub fn with_details(mut self, details: serde_json::Value) -> Self {
        self.details = Some(details);
        self
    }

    pub fn with_code(mut self, code: ErrorCode) -> Self {
        self.code = code;
        self
    }

    pub fn retryable(mut self, retryable: bool) -> Self {
        self.retryable = retryable;
        self
    }

    /// Builds an error from a native STATUS, classifying well-known codes.
    pub fn native(status: u16, context: impl Into<String>) -> Self {
        let code = domino_sys::err(status);
        let native_message = runtime::status_message(status);
        let (category, retryable) = classify(code);
        let context = context.into();
        let message = match &native_message {
            Some(m) if !context.is_empty() => format!("{context}: {m}"),
            Some(m) => m.clone(),
            None if !context.is_empty() => format!("{context} (native status 0x{status:04X})"),
            None => format!("native status 0x{status:04X}"),
        };
        Self { code: category, message, native_status: Some(status), native_message, retryable, details: None }
    }

    /// The masked native error code (flag bits removed), if any.
    pub fn native_code(&self) -> Option<u16> {
        self.native_status.map(domino_sys::err)
    }

    pub fn is_native(&self, code: u32) -> bool {
        self.native_code() == Some(code as u16)
    }
}

/// Converts a C API STATUS into `Result`, attaching context on failure.
#[inline]
pub fn check(status: u16, context: impl FnOnce() -> String) -> Result<()> {
    if status == 0 { Ok(()) } else { Err(DominoError::native(status, context())) }
}

/// Maps a masked native error code to an error category. Codes are taken from the Toolkit
/// error headers (nsferr.h, neterr.h, clerr.h, secerr.h, bsafeerr.h, oserr.h, niferr.h).
fn classify(code: u16) -> (ErrorCode, bool) {
    use domino_sys as s;
    match code as u32 {
        s::ERR_NOEXIST => (ErrorCode::DatabaseNotFound, false),
        s::ERR_EXISTS => (ErrorCode::DatabaseAlreadyExists, false),
        s::ERR_NOACCESS
        | s::ERR_OPEN_FILE
        | s::ERR_DEL_FILE
        | s::ERR_CREATE_FILE
        | s::ERR_CREATE_REP_FILE
        | s::ERR_NOT_AUTHOR
        | s::ERR_VIEW_NOACCESS
        | s::ERR_LOCALSEC_DBOPENFAILURE => (ErrorCode::AccessDenied, false),
        s::ERR_SERVER_NOT_RESPONDING | s::ERR_SERVER_NOT_FOUND | s::ERR_NO_NETBIOS => {
            (ErrorCode::ServerUnavailable, true)
        }
        s::ERR_BSAFE_PASSWORD_REQUIRED | s::ERR_BSAFE_USER_ABORT => (ErrorCode::AuthenticationRequired, false),
        s::ERR_NOTE_DELETED | s::ERR_INVALID_NOTE => (ErrorCode::DocumentNotFound, false),
        s::ERR_ITEM_NOT_FOUND => (ErrorCode::ItemNotFound, false),
        s::ERR_TIME_LIMIT_EXCEEDED | s::ERR_QUEP_MAX_SCANS_EXCEEDED | s::ERR_COMPUTE_TIMEOUT => (ErrorCode::QueryTimeout, false),
        _ => (ErrorCode::NativeApiError, false),
    }
}

impl From<std::io::Error> for DominoError {
    fn from(e: std::io::Error) -> Self {
        DominoError::new(ErrorCode::InvalidParameter, format!("I/O error: {e}"))
    }
}
