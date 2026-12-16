//! design_create_resource: new file-based design elements and JavaScript libraries from content.
//!
//! Style sheets, file resources and image resources have a Designer DXL form, so they are
//! created through the native DXL importer, which sets their design flags. XPages, custom
//! controls, themes and server JavaScript libraries have none, and the importer rewrites the
//! line endings of client JavaScript libraries (LF becomes CR): these are created as notes with
//! the items, `$Flags` and CD parameters Domino Designer writes for them (taken from
//! Designer-created elements), with the content written through the same native encoders as
//! design_update_source.

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use serde::{Deserialize, Serialize};

use crate::design::element::{self, DesignEntry, DesignSelector, SignatureInfo};
use crate::design::source::{self, Content, Storage, Unit};
use crate::design::DesignType;
use crate::dxl::{self, LogEntry};
use crate::error::{DominoError, ErrorCode, Result};
use crate::item::ItemValue;
use crate::note::Note;
use crate::{Access, Session};

use super::design::{ImportModeArg, import_design, open_full, reread};

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateResourceArgs {
    pub database_path: String,
    /// stylesheet, file_resource, image_resource, javascript_library, server_javascript_library,
    /// xpage, custom_control or theme.
    pub design_type: DesignType,
    /// Element name. For files this is the file name with its extension (`app.css`,
    /// `home.xsp`, `logo.png`, `oneui.theme`); `.xsp` is added to XPages and custom controls
    /// when missing.
    pub name: String,
    /// Text content (UTF-8).
    pub content: Option<String>,
    /// Binary content as base64 (file and image resources).
    pub content_base64: Option<String>,
    /// MIME type of a file resource (default: from the extension).
    pub mime_type: Option<String>,
    /// Custom controls: the `.xsp-config` XML (default: a minimal configuration naming the
    /// control).
    pub config: Option<String>,
    /// Additional names (aliases).
    #[serde(default)]
    pub aliases: Vec<String>,
    /// Report what would be created without writing.
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct CreateResourceResult {
    pub dry_run: bool,
    /// The created element (absent in a dry run).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub element: Option<DesignEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signature: Option<SignatureInfo>,
    /// dxl_importer or native_note.
    pub method: String,
    pub bytes: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub log: Vec<LogEntry>,
    pub warnings: Vec<String>,
}

const NOTE_CLASS_FORM: u16 = domino_sys::NOTE_CLASS_FORM as u16;
const NOTE_CLASS_FILTER: u16 = domino_sys::NOTE_CLASS_FILTER as u16;

/// Native layout of the types without a Designer DXL form: (note class, $Flags).
fn native_layout(t: DesignType) -> Option<(u16, &'static str)> {
    match t {
        DesignType::Xpage => Some((NOTE_CLASS_FORM, "gC~4K")),
        DesignType::CustomControl => Some((NOTE_CLASS_FORM, "gC~4;")),
        DesignType::Theme => Some((NOTE_CLASS_FORM, "34567Cg~`")),
        DesignType::JavascriptLibrary => Some((NOTE_CLASS_FILTER, "h534Q")),
        DesignType::ServerJavascriptLibrary => Some((NOTE_CLASS_FILTER, ".5834Q")),
        _ => None,
    }
}

fn mime_for(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "css" => "text/css",
        "js" => "application/javascript",
        "json" => "application/json",
        "html" | "htm" => "text/html",
        "xml" | "xsp" | "theme" => "application/xml",
        "txt" | "properties" => "text/plain",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "gif" => "image/gif",
        "jpg" | "jpeg" => "image/jpeg",
        "ico" => "image/x-icon",
        "pdf" => "application/pdf",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        _ => "application/octet-stream",
    }
}

fn content_bytes(a: &CreateResourceArgs) -> Result<Vec<u8>> {
    match (&a.content, &a.content_base64) {
        (Some(t), None) => Ok(t.as_bytes().to_vec()),
        (None, Some(b)) => B64.decode(b.trim()).map_err(|e| DominoError::invalid(format!("content_base64 is not valid base64: {e}"))),
        (Some(_), Some(_)) => Err(DominoError::invalid("provide either content or content_base64, not both")),
        (None, None) => Err(DominoError::invalid("provide content or content_base64")),
    }
}

fn title(name: &str, aliases: &[String]) -> String {
    std::iter::once(name).chain(aliases.iter().map(String::as_str)).collect::<Vec<_>>().join("|")
}

/// Designer DXL for the types that have one.
fn designer_dxl(a: &CreateResourceArgs, name: &str, bytes: &[u8]) -> Result<Option<String>> {
    let attr = |s: &str| dxl::escape(s);
    let alias = if a.aliases.is_empty() { String::new() } else { format!(" alias='{}'", attr(&a.aliases.join("|"))) };
    let head = |tag: &str, extra: String| format!("<?xml version='1.0' encoding='utf-8'?>\n<{tag} name='{}'{alias}{extra} xmlns='http://www.lotus.com/dxl'>", attr(name));
    let b64 = B64.encode(bytes);
    Ok(Some(match a.design_type {
        DesignType::Stylesheet => format!("{}<filedata>{b64}</filedata></stylesheetresource>", head("stylesheetresource", String::new())),
        DesignType::FileResource => {
            let mime = a.mime_type.clone().unwrap_or_else(|| mime_for(name).to_string());
            format!("{}<filedata>{b64}</filedata></fileresource>", head("fileresource", format!(" mimetype='{}'", attr(&mime))))
        }
        DesignType::ImageResource => {
            let format = match name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).as_deref() {
                Some("png") => "png",
                Some("gif") => "gif",
                Some("jpg") | Some("jpeg") => "jpeg",
                _ => return Err(DominoError::invalid("image resources must be .png, .gif, .jpg or .jpeg files")),
            };
            format!("{}<{format}>{b64}</{format}></imageresource>", head("imageresource", String::new()))
        }
        _ => return Ok(None),
    }))
}

fn default_config(name: &str) -> String {
    let stem = name.strip_suffix(".xsp").unwrap_or(name);
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<faces-config>\n  <faces-config-extension>\n    <namespace-uri>http://www.ibm.com/xsp/custom</namespace-uri>\n    <default-prefix>xc</default-prefix>\n  </faces-config-extension>\n  <composite-component>\n    <component-type>{stem}</component-type>\n    <composite-name>{stem}</composite-name>\n    <composite-file>/{stem}.xsp</composite-file>\n  </composite-component>\n</faces-config>\n"
    )
}

fn unit(id: &str, storage: Storage) -> Unit {
    Unit { id: id.into(), location: String::new(), language: String::new(), storage, content: Content::Text(String::new()) }
}

/// Creates a note with Designer's layout for `t` and writes its content natively.
fn create_native(db: &crate::database::Database, a: &CreateResourceArgs, name: &str, bytes: &[u8]) -> Result<DesignEntry> {
    let (class, flags) = native_layout(a.design_type).ok_or_else(|| DominoError::internal("no native layout"))?;
    let note = Note::create(db)?;
    note.set_class(class);
    let design_flags = (domino_sys::ITEM_SUMMARY | domino_sys::ITEM_SIGN) as u16;
    note.set_value("$TITLE", &ItemValue::Text { value: title(name, &a.aliases) }, design_flags)?;
    note.set_value("$Flags", &ItemValue::Text { value: flags.into() }, design_flags)?;
    note.set_value("$DesignerVersion", &ItemValue::Text { value: "8.5.3".into() }, design_flags)?;
    if matches!(a.design_type, DesignType::JavascriptLibrary | DesignType::ServerJavascriptLibrary) {
        note.set_value("$PublicAccess", &ItemValue::Text { value: "1".into() }, design_flags)?;
        let text = String::from_utf8(bytes.to_vec()).map_err(|_| DominoError::invalid("JavaScript library content must be UTF-8 text"))?;
        // CDEVENT parameters of Designer-created JavaScript libraries (client and server).
        let item = if a.design_type == DesignType::JavascriptLibrary { "$JavaScriptLibrary" } else { "$ServerJavaScriptLibrary" };
        let storage = Storage::Event { item, flags: 0, event_type: 22, action_type: 4, blob_max: 20000, nul: true };
        source::write_native(&note, &unit("source", storage), &Content::Text(text))?;
    } else {
        note.set_value("$FileNames", &ItemValue::Text { value: name.into() }, design_flags)?;
        let ext = name.rsplit_once('.').map(|(_, e)| e.to_string()).unwrap_or_default();
        let content = match String::from_utf8(bytes.to_vec()) {
            Ok(t) => Content::Text(t),
            Err(e) => Content::Binary(e.into_bytes()),
        };
        source::write_native(&note, &unit("source", Storage::File { data: "$FileData", size: "$FileSize", extension: ext }), &content)?;
        if a.design_type == DesignType::CustomControl {
            let config = a.config.clone().unwrap_or_else(|| default_config(name));
            if roxmltree::Document::parse(&config).is_err() {
                return Err(DominoError::invalid("config is not well-formed XML"));
            }
            source::write_native(&note, &unit("config", Storage::File { data: "$ConfigData", size: "$ConfigSize", extension: "xsp-config".into() }), &Content::Text(config))?;
        }
    }
    note.update(0).map_err(|e| if e.code == ErrorCode::ServerUnavailable { e.with_code(ErrorCode::OutcomeUnknown) } else { e })?;
    let unid = crate::util::unid_hex(&note.unid());
    drop(note);
    reread(db, &unid)
}

pub fn create_resource(s: &mut Session, a: CreateResourceArgs) -> Result<CreateResourceResult> {
    let supported = [
        DesignType::Stylesheet,
        DesignType::FileResource,
        DesignType::ImageResource,
        DesignType::JavascriptLibrary,
        DesignType::ServerJavascriptLibrary,
        DesignType::Xpage,
        DesignType::CustomControl,
        DesignType::Theme,
    ];
    if !supported.contains(&a.design_type) {
        return Err(DominoError::invalid(format!(
            "design_create_resource creates {}; use design_create with DXL for {}",
            supported.iter().map(|t| t.to_string()).collect::<Vec<_>>().join(", "),
            a.design_type
        )));
    }
    let mut name = a.name.trim().to_string();
    if name.is_empty() || name.contains('|') {
        return Err(DominoError::invalid("name must be non-empty and must not contain '|'"));
    }
    if matches!(a.design_type, DesignType::Xpage | DesignType::CustomControl) && !name.to_ascii_lowercase().ends_with(".xsp") {
        name.push_str(".xsp");
    }
    let bytes = content_bytes(&a)?;
    let dxl_text = designer_dxl(&a, &name, &bytes)?;
    let method = if dxl_text.is_some() { "dxl_importer" } else { "native_note" };
    let mut base_warnings: Vec<String> = Vec::new();
    match a.design_type {
        DesignType::Xpage | DesignType::CustomControl => base_warnings.push(
            "the C API has no XPages compiler: the element holds the XSP source but no generated Java classes, so it does not run until the application is built in Domino Designer".into(),
        ),
        DesignType::Theme | DesignType::JavascriptLibrary | DesignType::ServerJavascriptLibrary => base_warnings.push("created natively with the items Domino Designer writes for this type; open it in Designer once to confirm it before relying on it".into()),
        _ => {}
    }
    s.with_db(&a.database_path, if a.dry_run { Access::Read } else { Access::Write }, |s, db| {
        let mut warnings = base_warnings.clone();
        // Names are unique per design type.
        let sel = DesignSelector { design_type: Some(a.design_type), name: Some(name.clone()), ..Default::default() };
        if let Ok(e) = element::resolve(db, &sel) {
            return Err(DominoError::new(ErrorCode::AmbiguousDesignName, format!("{} '{}' already exists ({}); change it with design_update_source", a.design_type, e.name, e.unid)));
        }
        if a.dry_run {
            return Ok(CreateResourceResult { dry_run: true, element: None, signature: None, method: method.into(), bytes: bytes.len(), log: vec![], warnings });
        }
        let (entry, log) = match &dxl_text {
            Some(text) => {
                let r = import_design(s, db, &a.database_path, text, ImportModeArg::Create, false, Some(false), None, "design_create_resource")?;
                warnings.extend(r.warnings);
                let e = r.created.into_iter().next().ok_or_else(|| DominoError::new(ErrorCode::InvalidDxl, "the native importer created nothing").with_details(serde_json::json!({ "log": r.log })))?;
                (e, r.log)
            }
            None => (create_native(db, &a, &name, &bytes)?, vec![]),
        };
        if entry.design_type != a.design_type {
            warnings.push(format!("the new element classifies as {}, not {}", entry.design_type, a.design_type));
        }
        warnings.push("the element is unsigned; sign it with design_sign if it must run with signer rights".into());
        let signature = element::signature(&open_full(db, &entry)?);
        Ok(CreateResourceResult { dry_run: false, element: Some(entry), signature: Some(signature), method: method.into(), bytes: bytes.len(), log, warnings })
    })
}
