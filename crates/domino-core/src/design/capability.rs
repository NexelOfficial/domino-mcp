//! Machine-readable design capability matrix (mirrored in docs/design-elements.md).
//!
//! States are deliberately conservative: `verified` is only used for operations exercised
//! against a real Notes runtime by the integration tests; everything else that exists in code
//! is `implemented_unverified`.

use serde::Serialize;

use super::DesignType;

#[derive(Debug, Clone, Copy, Serialize, schemars::JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityState {
    Verified,
    ImplementedUnverified,
    UnsupportedByRuntime,
    UnsupportedRemotely,
    RequiresNewerVersion,
    NotImplemented,
    NotApplicable,
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct DesignCapability {
    pub design_type: DesignType,
    pub list: CapabilityState,
    pub read: CapabilityState,
    pub create: CapabilityState,
    pub update: CapabilityState,
    pub delete: CapabilityState,
    pub structured_json: CapabilityState,
    pub dxl_export: CapabilityState,
    pub dxl_import: CapabilityState,
    pub raw_native: CapabilityState,
    pub source_extraction: CapabilityState,
    pub source_modification: CapabilityState,
    pub native_compilation: CapabilityState,
    pub signing: CapabilityState,
    pub local_execution: CapabilityState,
    pub remote_execution: CapabilityState,
    pub minimum_runtime_version: &'static str,
    pub notes: &'static str,
}

use CapabilityState::*;

/// Marks operations exercised against a real Notes 14.5.1 runtime on scratch databases.
macro_rules! verified {
    ($c:ident; $($f:ident),+ $(,)?) => {{ $( $c.$f = Verified; )+ }};
}

fn base(t: DesignType) -> DesignCapability {
    // Generic note/DXL operations apply to every design type.
    DesignCapability {
        design_type: t,
        list: ImplementedUnverified,
        read: ImplementedUnverified,
        create: ImplementedUnverified,
        update: ImplementedUnverified,
        delete: ImplementedUnverified,
        structured_json: NotImplemented,
        dxl_export: ImplementedUnverified,
        dxl_import: ImplementedUnverified,
        raw_native: ImplementedUnverified,
        source_extraction: NotApplicable,
        source_modification: NotApplicable,
        native_compilation: NotApplicable,
        // design_sign (NSFNoteSign) applies to every design note.
        signing: ImplementedUnverified,
        local_execution: NotApplicable,
        remote_execution: NotApplicable,
        minimum_runtime_version: "12.0.2",
        notes: "",
    }
}

pub fn matrix() -> Vec<DesignCapability> {
    DesignType::ALL.iter().map(|&t| capability(t)).collect()
}

pub fn capability(t: DesignType) -> DesignCapability {
    let mut c = base(t);
    match t {
        DesignType::Form | DesignType::Subform => {
            c.structured_json = ImplementedUnverified;
            c.create = ImplementedUnverified;
            c.update = ImplementedUnverified;
            c.dxl_import = ImplementedUnverified;
            c.source_extraction = ImplementedUnverified;
            c.source_modification = ImplementedUnverified;
            c.native_compilation = ImplementedUnverified;
            c.notes = "Structured field/event editing via DXL round-trip; formulas validated with NSFFormulaCompile; LotusScript events compiled by the native DXL importer.";
        }
        DesignType::View | DesignType::Folder => {
            c.structured_json = ImplementedUnverified;
            c.create = ImplementedUnverified;
            c.update = ImplementedUnverified;
            c.dxl_import = ImplementedUnverified;
            c.source_extraction = ImplementedUnverified;
            c.source_modification = ImplementedUnverified;
            c.native_compilation = ImplementedUnverified;
            c.notes = "Columns and selection formula editing via DXL round-trip; formulas validated with NSFFormulaCompile.";
        }
        DesignType::Page | DesignType::SharedField | DesignType::SharedColumn | DesignType::Outline | DesignType::Navigator | DesignType::Frameset | DesignType::SharedAction => {
            c.notes = "Generic design CRUD via DXL; structured view limited to common attributes.";
        }
        DesignType::Agent => {
            c.create = ImplementedUnverified;
            c.update = ImplementedUnverified;
            c.dxl_import = ImplementedUnverified;
            c.source_extraction = ImplementedUnverified;
            c.source_modification = ImplementedUnverified;
            c.native_compilation = ImplementedUnverified;
            c.structured_json = ImplementedUnverified;
            c.local_execution = ImplementedUnverified;
            c.remote_execution = ImplementedUnverified;
            c.notes = "LotusScript and formula agents. LotusScript compiled with NSFNoteLSCompileExt. Execution (agent_run, AgentRun) is opt-in (features.agent_execution), needs a signed agent (AgentOpen refuses unsigned ones) and runs in this process; for a database on a server the agent runs here against the remote database, not on the server.";
        }
        DesignType::ScriptLibrary => {
            c.create = ImplementedUnverified;
            c.update = ImplementedUnverified;
            c.dxl_import = ImplementedUnverified;
            c.source_extraction = ImplementedUnverified;
            c.source_modification = ImplementedUnverified;
            c.native_compilation = ImplementedUnverified;
            c.notes = "LotusScript source in $ScriptLib items; compiled with NSFNoteLSCompileExt.";
        }
        DesignType::JavascriptLibrary | DesignType::ServerJavascriptLibrary => {
            c.source_extraction = ImplementedUnverified;
            c.source_modification = ImplementedUnverified;
            c.native_compilation = UnsupportedByRuntime;
            c.notes = "Source stored as CDEVENT/CDBLOBPART text; created from content with design_create_resource; no native compilation exists for JavaScript.";
        }
        DesignType::JavaLibrary => {
            c.source_extraction = NotImplemented;
            c.source_modification = NotImplemented;
            c.native_compilation = UnsupportedByRuntime;
            c.notes = "Java libraries are readable/writable as DXL/raw notes only; Java compilation is not available through the C API.";
        }
        DesignType::DatabaseScript => {
            c.source_extraction = ImplementedUnverified;
            c.source_modification = ImplementedUnverified;
            c.native_compilation = ImplementedUnverified;
            c.notes = "The database's LotusScript events (Postopen, Queryclose, ...) in $ScriptLib items, edited like a script library; compiled with NSFNoteLSCompileExt.";
        }
        DesignType::Xpage | DesignType::CustomControl => {
            c.create = ImplementedUnverified;
            c.update = ImplementedUnverified;
            c.source_extraction = ImplementedUnverified;
            c.source_modification = ImplementedUnverified;
            c.native_compilation = UnsupportedByRuntime;
            c.notes = "XSP source stored in $FileData (CDFILEHEADER/CDFILESEGMENT); created from content with design_create_resource. The C API provides no XPages compiler: new or changed XSP source has no (or stale) generated Java classes until the application is built in Designer; responses report compilation as unsupported.";
        }
        DesignType::XspProperties => {
            c.source_extraction = ImplementedUnverified;
            c.source_modification = ImplementedUnverified;
            c.native_compilation = NotApplicable;
            c.notes = "Localization bundles generated for XPages/custom controls; normally maintained by Designer. Listed only when requested.";
        }
        DesignType::FileResource | DesignType::Stylesheet | DesignType::Theme => {
            c.create = ImplementedUnverified;
            c.update = ImplementedUnverified;
            c.source_extraction = ImplementedUnverified;
            c.source_modification = ImplementedUnverified;
            c.notes = "Content stored in $FileData as CDFILEHEADER/CDFILESEGMENT records; text and base64 binary content supported; created from content with design_create_resource.";
        }
        DesignType::ImageResource => {
            c.create = ImplementedUnverified;
            c.update = ImplementedUnverified;
            c.source_extraction = NotImplemented;
            c.source_modification = NotImplemented;
            c.notes = "Image data is stored in $ImageData as rich-text image records, which design_get_source does not decode: read and replace images as DXL (<imageresource> with <png>, <gif> or <jpeg> base64 data). Created from PNG, GIF or JPEG content with design_create_resource.";
        }
        DesignType::JavaResource | DesignType::WebService => {
            c.create = NotImplemented;
            c.update = ImplementedUnverified;
            c.notes = "DXL/raw access only.";
        }
        DesignType::AboutDocument | DesignType::UsingDocument | DesignType::DatabaseIcon => {
            c.create = NotApplicable;
            c.delete = NotApplicable;
            c.notes = "Single-instance design notes (the default note of their class): identified by type, not UNID, when importing source; read/update via DXL.";
        }
        DesignType::Other => {}
    }
    // Live-runtime results (Notes 14.5.1 64-bit, Windows, local scratch NSFs).
    // Source-control round trip: every element of the discussion template exported with
    // application_export_source and imported into a new database with application_import_source.
    if matches!(
        t,
        DesignType::Form
            | DesignType::Subform
            | DesignType::Page
            | DesignType::Frameset
            | DesignType::View
            | DesignType::Folder
            | DesignType::Outline
            | DesignType::SharedField
            | DesignType::SharedAction
            | DesignType::Agent
            | DesignType::ScriptLibrary
            | DesignType::JavascriptLibrary
            | DesignType::ServerJavascriptLibrary
            | DesignType::Xpage
            | DesignType::CustomControl
            | DesignType::XspProperties
            | DesignType::FileResource
            | DesignType::Stylesheet
            | DesignType::ImageResource
            | DesignType::Theme
            | DesignType::AboutDocument
            | DesignType::UsingDocument
            | DesignType::DatabaseIcon
            | DesignType::Other
    ) {
        verified!(c; list, read, dxl_export, dxl_import);
        if c.create != NotApplicable {
            c.create = Verified;
        }
    }
    match t {
        DesignType::Form => verified!(c; list, read, create, update, delete, dxl_export, dxl_import, raw_native, structured_json, source_extraction, source_modification, native_compilation, signing),
        DesignType::View => verified!(c; list, read, update, dxl_export, dxl_import, raw_native, structured_json, source_extraction, source_modification, native_compilation, signing),
        DesignType::Agent => verified!(c; list, read, create, update, dxl_export, dxl_import, raw_native, structured_json, source_extraction, source_modification, native_compilation, signing, local_execution),
        DesignType::ScriptLibrary => verified!(c; list, read, update, dxl_export, raw_native, source_extraction, source_modification, native_compilation, signing),
        DesignType::JavascriptLibrary => verified!(c; list, read, source_extraction, source_modification, signing),
        DesignType::Xpage => verified!(c; list, read, source_extraction, source_modification),
        DesignType::FileResource | DesignType::CustomControl | DesignType::Stylesheet => verified!(c; list, read, update, source_extraction, source_modification),
        DesignType::ServerJavascriptLibrary | DesignType::Theme => verified!(c; list, read, source_extraction),
        DesignType::DatabaseIcon | DesignType::UsingDocument => verified!(c; update),
        _ => {}
    }
    c
}
