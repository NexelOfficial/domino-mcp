//! Runtime capability detection: which C API functions the loaded runtime exports.
//!
//! An exported function only shows that the local runtime has it; remote servers may still
//! reject an operation, which is reported per call.

use domino_sys::NotesApi;
use serde::Serialize;

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct SymbolCapability {
    pub name: &'static str,
    pub available: bool,
    pub required: bool,
    pub used_for: &'static str,
}

macro_rules! symbols {
    ($api:expr; $( $name:ident => ($required:expr, $used:expr) ),* $(,)?) => {
        vec![ $( SymbolCapability { name: stringify!($name), available: $api.$name.is_ok(), required: $required, used_for: $used } ),* ]
    };
}

pub fn detect_symbols(api: &NotesApi) -> Vec<SymbolCapability> {
    symbols![api;
        NotesInitExtended => (true, "runtime initialization"),
        NotesTerm => (true, "runtime shutdown"),
        OSLoadString => (true, "native error messages"),
        OSTranslate => (true, "LMBCS conversion"),
        OSTranslate32 => (false, "LMBCS conversion of values over 64 KB"),
        OSPathNetConstruct => (true, "remote database paths"),
        OSGetDataDirectory => (true, "data directory"),
        SECKFMUserInfo => (true, "effective identity"),
        SECKFMSwitchToIDFile => (false, "opening the Notes ID with password_file"),
        NSFDbOpen => (true, "database access"),
        NSFDbClose => (true, "database access"),
        NSFDbInfoGet => (true, "database metadata"),
        NSFDbPathGet => (true, "database metadata"),
        NSFDbGetMajMinVersion => (false, "host version of a database"),
        NSFDbMajorMinorVersionGet => (false, "ODS version"),
        NSFDbCreate => (false, "database creation"),
        NSFDbCreateAndCopy => (false, "database creation from template"),
        NSFDbCreateACLFromTemplate => (false, "initial ACL of new databases"),
        NSFDbDelete => (false, "database deletion"),
        NSFNoteOpenExt => (true, "documents and design notes"),
        NSFNoteOpenByUNIDExtended => (true, "documents by UNID"),
        NSFNoteCreate => (true, "document creation"),
        NSFNoteUpdateExtended => (true, "document updates"),
        NSFNoteDeleteExtended => (false, "document deletion"),
        NSFNoteCopy => (false, "design element UNID restoration"),
        NSFDbGetNoteInfoByUNID => (false, "design element UNID restoration"),
        NSFItemInfoNext => (true, "item enumeration"),
        NSFItemAppend => (true, "item writes"),
        NSFNoteAttachFile => (false, "attachments"),
        NSFNoteExtractFile => (false, "attachments"),
        NSFNoteComputeWithForm => (false, "compute with form"),
        NSFSearch => (true, "formula search and design enumeration"),
        NSFFormulaCompile => (false, "formula validation"),
        NSFFormulaDecompile => (false, "formula agent source"),
        NSFQueryDBExt2 => (false, "DQL (Domino Query Language)"),
        NSFQueryDBAddArgs => (false, "DQL query variables"),
        FTIndex => (false, "full-text indexing"),
        FTSearch => (false, "full-text search"),
        NIFOpenCollection => (false, "view access"),
        NIFReadEntries => (false, "view entries"),
        NIFFindByKey => (false, "view key lookup"),
        NIFFindDesignNoteExt => (false, "design lookup by name"),
        FolderDocAdd => (false, "folder changes"),
        FolderDocCount => (false, "folder contents"),
        DXLCreateExporter => (false, "DXL export"),
        DXLCreateImporter => (false, "DXL import"),
        NSFNoteLSCompileExt => (false, "LotusScript compilation with diagnostics"),
        NSFNoteSign => (false, "design signing"),
        NSFNoteSignHotspots => (false, "signing of rich-text hotspots"),
        NSFNoteVerifySignature => (false, "signature inspection"),
        NSFDbReadACL => (false, "ACL access"),
        NSFDbStoreACL => (false, "ACL changes"),
        ACLLookupAccess => (false, "effective access"),
        NSFBuildNamesList => (false, "effective access"),
        AgentOpen => (false, "agent execution"),
        AgentCreateRunContext => (false, "agent execution"),
        AgentRun => (false, "agent execution"),
        AgentQueryStdoutBuffer => (false, "agent output"),
    ]
}

pub fn missing_required(symbols: &[SymbolCapability]) -> Option<Vec<&'static str>> {
    let missing: Vec<&'static str> = symbols.iter().filter(|s| s.required && !s.available).map(|s| s.name).collect();
    if missing.is_empty() { None } else { Some(missing) }
}

/// True when the named symbol was found in the loaded runtime.
pub fn has(symbols: &[SymbolCapability], name: &str) -> bool {
    symbols.iter().any(|s| s.name == name && s.available)
}
