//! Design element classification and management.
//!
//! Classification uses the note class plus the `$Flags` item, evaluated with the official
//! `DFLAGPAT_*` patterns from stdnames.h (pattern syntax documented there: `+` any of the
//! flags, `-` none of the flags, `*` all of the flags, `(` a combination).

pub mod capability;
pub mod cd;
pub mod compile;
pub mod deps;
pub mod dxledit;
pub mod element;
pub mod fields;
pub mod snapshot;
pub mod source;
pub mod structure;
pub mod flags;

use serde::{Deserialize, Serialize};

use flags::matches;

/// Design element types. Serialized as snake_case strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DesignType {
    Form,
    Subform,
    Page,
    Frameset,
    View,
    Folder,
    Navigator,
    SharedColumn,
    SharedField,
    Outline,
    Agent,
    ScriptLibrary,
    JavascriptLibrary,
    ServerJavascriptLibrary,
    JavaLibrary,
    DatabaseScript,
    SharedAction,
    Xpage,
    CustomControl,
    /// Localization bundle (`.properties`) generated for an XPage or custom control.
    XspProperties,
    FileResource,
    Stylesheet,
    ImageResource,
    Theme,
    JavaResource,
    WebService,
    AboutDocument,
    UsingDocument,
    DatabaseIcon,
    Other,
}

impl DesignType {
    pub const ALL: &'static [DesignType] = &[
        DesignType::Form,
        DesignType::Subform,
        DesignType::Page,
        DesignType::Frameset,
        DesignType::View,
        DesignType::Folder,
        DesignType::Navigator,
        DesignType::SharedColumn,
        DesignType::SharedField,
        DesignType::Outline,
        DesignType::Agent,
        DesignType::ScriptLibrary,
        DesignType::JavascriptLibrary,
        DesignType::ServerJavascriptLibrary,
        DesignType::JavaLibrary,
        DesignType::DatabaseScript,
        DesignType::SharedAction,
        DesignType::Xpage,
        DesignType::CustomControl,
        DesignType::XspProperties,
        DesignType::FileResource,
        DesignType::Stylesheet,
        DesignType::ImageResource,
        DesignType::Theme,
        DesignType::JavaResource,
        DesignType::WebService,
        DesignType::AboutDocument,
        DesignType::UsingDocument,
        DesignType::DatabaseIcon,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            DesignType::Form => "form",
            DesignType::Subform => "subform",
            DesignType::Page => "page",
            DesignType::Frameset => "frameset",
            DesignType::View => "view",
            DesignType::Folder => "folder",
            DesignType::Navigator => "navigator",
            DesignType::SharedColumn => "shared_column",
            DesignType::SharedField => "shared_field",
            DesignType::Outline => "outline",
            DesignType::Agent => "agent",
            DesignType::ScriptLibrary => "script_library",
            DesignType::JavascriptLibrary => "javascript_library",
            DesignType::ServerJavascriptLibrary => "server_javascript_library",
            DesignType::JavaLibrary => "java_library",
            DesignType::DatabaseScript => "database_script",
            DesignType::SharedAction => "shared_action",
            DesignType::Xpage => "xpage",
            DesignType::CustomControl => "custom_control",
            DesignType::XspProperties => "xsp_properties",
            DesignType::FileResource => "file_resource",
            DesignType::Stylesheet => "stylesheet",
            DesignType::ImageResource => "image_resource",
            DesignType::Theme => "theme",
            DesignType::JavaResource => "java_resource",
            DesignType::WebService => "web_service",
            DesignType::AboutDocument => "about_document",
            DesignType::UsingDocument => "using_document",
            DesignType::DatabaseIcon => "database_icon",
            DesignType::Other => "other",
        }
    }

    /// The note class that stores this design type.
    pub fn note_class(self) -> u16 {
        use domino_sys::*;
        (match self {
            DesignType::Form
            | DesignType::Subform
            | DesignType::Page
            | DesignType::Frameset
            | DesignType::SharedAction
            | DesignType::Xpage
            | DesignType::CustomControl
            | DesignType::XspProperties
            | DesignType::FileResource
            | DesignType::Stylesheet
            | DesignType::ImageResource
            | DesignType::Theme
            | DesignType::JavaResource => NOTE_CLASS_FORM,
            DesignType::View | DesignType::Folder | DesignType::Navigator | DesignType::SharedColumn => NOTE_CLASS_VIEW,
            DesignType::SharedField => NOTE_CLASS_FIELD,
            DesignType::Outline
            | DesignType::Agent
            | DesignType::ScriptLibrary
            | DesignType::JavascriptLibrary
            | DesignType::ServerJavascriptLibrary
            | DesignType::JavaLibrary
            | DesignType::DatabaseScript
            | DesignType::WebService => NOTE_CLASS_FILTER,
            DesignType::AboutDocument => NOTE_CLASS_INFO,
            DesignType::UsingDocument => NOTE_CLASS_HELP,
            DesignType::DatabaseIcon => NOTE_CLASS_ICON,
            DesignType::Other => NOTE_CLASS_ALLNONDATA,
        }) as u16
    }

    /// Directory used for this type in source exports (modeled on the Designer on-disk layout).
    pub fn export_dir(self) -> &'static str {
        match self {
            DesignType::Form => "Forms",
            DesignType::Subform => "SharedElements/Subforms",
            DesignType::Page => "Pages",
            DesignType::Frameset => "Framesets",
            DesignType::View => "Views",
            DesignType::Folder => "Folders",
            DesignType::Navigator => "SharedElements/Navigators",
            DesignType::SharedColumn => "SharedElements/Columns",
            DesignType::SharedField => "SharedElements/Fields",
            DesignType::Outline => "SharedElements/Outlines",
            DesignType::Agent => "Code/Agents",
            DesignType::ScriptLibrary
            | DesignType::JavascriptLibrary
            | DesignType::ServerJavascriptLibrary
            | DesignType::JavaLibrary => "Code/ScriptLibraries",
            DesignType::DatabaseScript => "Code/DatabaseScript",
            DesignType::SharedAction => "Code/Actions",
            DesignType::Xpage | DesignType::XspProperties => "XPages",
            DesignType::CustomControl => "CustomControls",
            DesignType::FileResource => "Resources/Files",
            DesignType::Stylesheet => "Resources/StyleSheets",
            DesignType::ImageResource => "Resources/Images",
            DesignType::Theme => "Resources/Themes",
            DesignType::JavaResource => "Resources/Applets",
            DesignType::WebService => "Code/WebServices",
            DesignType::AboutDocument | DesignType::UsingDocument | DesignType::DatabaseIcon => "AppProperties",
            DesignType::Other => "Other",
        }
    }
}

impl std::fmt::Display for DesignType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Classifies a design note from its note class and `$Flags` value using the DFLAGPAT_*
/// patterns of stdnames.h.
pub fn classify(note_class: u16, flags: &str) -> DesignType {
    let class = (note_class as u32) & !domino_sys::NOTE_CLASS_DEFAULT;
    match class {
        domino_sys::NOTE_CLASS_FORM => {
            if matches(flags, "*g2") && (flags.contains('K') || flags.contains(';')) {
                DesignType::XspProperties // DESIGN_FLAG_PROPFILE on an xpage/cc file note
            } else if matches(flags, "*gK") {
                DesignType::Xpage // DFLAGPAT_XSPPAGE
            } else if matches(flags, "*g;") {
                DesignType::CustomControl // DFLAGPAT_XSPCC
            } else if matches(flags, "(+-*g`") {
                DesignType::Theme // DFLAGPAT_STYLEKIT
            } else if matches(flags, "+=") {
                DesignType::Stylesheet // DFLAGPAT_STYLE_SHEET_RESOURCE
            } else if matches(flags, "+i") {
                DesignType::ImageResource // DFLAGPAT_IMAGE_RESOURCE
            } else if matches(flags, "+@") {
                DesignType::JavaResource // DFLAGPAT_JAVA_RESOURCE
            } else if matches(flags, "+g") {
                DesignType::FileResource // DFLAGPAT_FILE family (incl. html/jsp/java files)
            } else if matches(flags, "+#") {
                DesignType::Frameset // DFLAGPAT_FRAMESET
            } else if matches(flags, "+W") {
                DesignType::Page // DFLAGPAT_WEBPAGE
            } else if matches(flags, "+U") {
                DesignType::Subform // DFLAGPAT_SUBFORM_ALL_VERSIONS
            } else if matches(flags, "+y") {
                DesignType::SharedAction // DFLAGPAT_SACTIONS_DESIGN
            } else if matches(flags, "+|:") {
                DesignType::Other // composite application / wiring properties
            } else {
                DesignType::Form
            }
        }
        domino_sys::NOTE_CLASS_VIEW => {
            if matches(flags, "*G") {
                DesignType::Navigator // DFLAGPAT_VIEWMAP_ALL_VERSIONS
            } else if matches(flags, "*^") {
                DesignType::SharedColumn // DFLAGPAT_SHARED_COLS
            } else if matches(flags, "*F") {
                DesignType::Folder // DFLAGPAT_FOLDER_ALL_VERSIONS
            } else {
                DesignType::View
            }
        }
        domino_sys::NOTE_CLASS_FILTER => {
            if matches(flags, "+sh.") {
                // DFLAGPAT_SCRIPTLIB: JS and server JS libraries may lack the 's' flag.
                if matches(flags, "*sj") {
                    DesignType::JavaLibrary // DFLAGPAT_SCRIPTLIB_JAVA
                } else if matches(flags, "+.") {
                    DesignType::ServerJavascriptLibrary // DFLAGPAT_SCRIPTLIB_SERVER_JS
                } else if matches(flags, "+h") {
                    DesignType::JavascriptLibrary // DFLAGPAT_SCRIPTLIB_JS
                } else {
                    DesignType::ScriptLibrary // DFLAGPAT_SCRIPTLIB_LS
                }
            } else if matches(flags, "+t") {
                DesignType::DatabaseScript // DFLAGPAT_DATABASESCRIPT
            } else if matches(flags, "+m") {
                DesignType::Outline // DFLAGPAT_SITEMAP (outlines are site maps)
            } else if matches(flags, "+{") {
                DesignType::WebService // DFLAGPAT_WEBSERVICE
            } else {
                DesignType::Agent
            }
        }
        domino_sys::NOTE_CLASS_FIELD => DesignType::SharedField,
        domino_sys::NOTE_CLASS_INFO => DesignType::AboutDocument,
        domino_sys::NOTE_CLASS_HELP => DesignType::UsingDocument,
        domino_sys::NOTE_CLASS_ICON => DesignType::DatabaseIcon,
        _ => DesignType::Other,
    }
}

/// Splits a `$TITLE` value into the display name and aliases (`Name|Alias1|Alias2`).
/// Multi-value titles (text lists) are joined by the caller with `|` first.
pub fn split_title(title: &str) -> (String, Vec<String>) {
    let mut parts = title.split('|').map(|s| s.trim().to_string());
    let name = parts.next().unwrap_or_default();
    let aliases = parts.filter(|s| !s.is_empty()).collect();
    (name, aliases)
}

#[cfg(test)]
mod tests {
    use super::*;
    use domino_sys::*;

    #[test]
    fn classification() {
        assert_eq!(classify(NOTE_CLASS_FORM as u16, ""), DesignType::Form);
        assert_eq!(classify(NOTE_CLASS_FORM as u16, "U"), DesignType::Subform);
        assert_eq!(classify(NOTE_CLASS_FORM as u16, "W"), DesignType::Page);
        assert_eq!(classify(NOTE_CLASS_FORM as u16, "gC~4K"), DesignType::Xpage);
        assert_eq!(classify(NOTE_CLASS_FORM as u16, "gC~4;"), DesignType::CustomControl);
        assert_eq!(classify(NOTE_CLASS_FORM as u16, "gC~4;2"), DesignType::XspProperties);
        assert_eq!(classify(NOTE_CLASS_FORM as u16, "gC~4K2"), DesignType::XspProperties);
        assert_eq!(classify(NOTE_CLASS_FORM as u16, "g34="), DesignType::Stylesheet);
        assert_eq!(classify(NOTE_CLASS_FORM as u16, "g34"), DesignType::FileResource);
        assert_eq!(classify(NOTE_CLASS_FORM as u16, "i"), DesignType::ImageResource);
        assert_eq!(classify(NOTE_CLASS_FORM as u16, "g`"), DesignType::Theme);
        assert_eq!(classify(NOTE_CLASS_VIEW as u16, ""), DesignType::View);
        assert_eq!(classify(NOTE_CLASS_VIEW as u16, "F"), DesignType::Folder);
        assert_eq!(classify(NOTE_CLASS_VIEW as u16, "G"), DesignType::Navigator);
        assert_eq!(classify(NOTE_CLASS_VIEW as u16, "^"), DesignType::SharedColumn);
        assert_eq!(classify(NOTE_CLASS_FILTER as u16, "s"), DesignType::ScriptLibrary);
        assert_eq!(classify(NOTE_CLASS_FILTER as u16, "sh"), DesignType::JavascriptLibrary);
        assert_eq!(classify(NOTE_CLASS_FILTER as u16, "s."), DesignType::ServerJavascriptLibrary);
        assert_eq!(classify(NOTE_CLASS_FILTER as u16, "sj"), DesignType::JavaLibrary);
        assert_eq!(classify(NOTE_CLASS_FILTER as u16, ".5834Q"), DesignType::ServerJavascriptLibrary);
        assert_eq!(classify(NOTE_CLASS_FILTER as u16, "h534Q"), DesignType::JavascriptLibrary);
        assert_eq!(classify(NOTE_CLASS_FILTER as u16, "t"), DesignType::DatabaseScript);
        assert_eq!(classify(NOTE_CLASS_FILTER as u16, "m"), DesignType::Outline);
        assert_eq!(classify(NOTE_CLASS_FILTER as u16, "fL"), DesignType::Agent);
        assert_eq!(classify(NOTE_CLASS_FIELD as u16, ""), DesignType::SharedField);
    }

    #[test]
    fn titles() {
        assert_eq!(split_title("Customer|cust"), ("Customer".into(), vec!["cust".into()]));
        assert_eq!(split_title("Main"), ("Main".into(), vec![]));
    }
}
