//! Extraction of references from one design element to others.
//!
//! Two kinds of evidence are distinguished:
//! - `declared`: structural references Domino itself resolves by name (DXL `subformref`,
//!   `sharedfieldref`, `embeddedview`, ..., LotusScript `Use`, XSP custom-control tags and
//!   resource attributes).
//! - `heuristic`: names found as string literals in code (`@DbLookup` view names,
//!   `@Command([Compose]; "Form")`, `db.GetView("...")`, `Form = "..."` in selection formulas).
//!   Computed names and names built at run time cannot be found.

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;

use super::element::DesignEntry;
use super::source::{Content, Unit};
use super::DesignType;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Certainty {
    Declared,
    Heuristic,
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Resolved {
    pub unid: String,
    pub name: String,
    pub design_type: DesignType,
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Reference {
    /// uses_library, subform, shared_field, shared_action, shared_column, embedded_view,
    /// embedded_outline, image, custom_control, script_resource, stylesheet, view_lookup,
    /// view_open, form_compose, form_reference, page_open, frameset_open, navigator_open,
    /// agent_run, theme_extends.
    pub kind: String,
    /// The name as written in the source.
    pub target: String,
    /// Design types the name may refer to.
    pub target_types: Vec<DesignType>,
    /// Source unit or DXL element holding the reference.
    pub location: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    pub certainty: Certainty,
    /// Set when the reference points into another database (the database expression as written).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external_database: Option<String>,
    /// The element the name resolves to in this database, when it does.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved: Option<Resolved>,
}

impl Reference {
    fn new(kind: &str, target: &str, types: &[DesignType], location: &str, line: Option<u32>, certainty: Certainty) -> Self {
        Reference {
            kind: kind.into(),
            target: target.trim().to_string(),
            target_types: types.to_vec(),
            location: location.into(),
            line,
            certainty,
            external_database: None,
            resolved: None,
        }
    }
}

fn line_of(text: &str, offset: usize) -> u32 {
    text[..offset].matches('\n').count() as u32 + 1
}

struct Rule {
    re: Regex,
    kind: &'static str,
    types: &'static [DesignType],
    /// Capture group with the name.
    group: usize,
    /// Capture group with the database expression, for rules that can target another database.
    db_group: Option<usize>,
}

fn re(p: &str) -> Regex {
    Regex::new(p).expect("valid built-in pattern")
}

static FORMULA_RULES: LazyLock<Vec<Rule>> = LazyLock::new(|| {
    use DesignType::*;
    let r = re;
    vec![
        Rule { re: r(r#"(?i)@Command\s*\(\s*\[\s*Compose\s*\]\s*;\s*(?:([^;\)]*?)\s*;\s*)?"([^"]+)"\s*\)"#), kind: "form_compose", types: &[Form], group: 2, db_group: Some(1) },
        Rule { re: r(r#"(?i)@Command\s*\(\s*\[\s*OpenView\s*\]\s*;\s*"([^"]+)""#), kind: "view_open", types: &[View, Folder], group: 1, db_group: None },
        Rule { re: r(r#"(?i)@Command\s*\(\s*\[\s*OpenPage\s*\]\s*;\s*"([^"]+)""#), kind: "page_open", types: &[Page], group: 1, db_group: None },
        Rule { re: r(r#"(?i)@Command\s*\(\s*\[\s*OpenFrameset\s*\]\s*;\s*"([^"]+)""#), kind: "frameset_open", types: &[Frameset], group: 1, db_group: None },
        Rule { re: r(r#"(?i)@Command\s*\(\s*\[\s*OpenNavigator\s*\]\s*;\s*"([^"]+)""#), kind: "navigator_open", types: &[Navigator], group: 1, db_group: None },
        Rule { re: r(r#"(?i)@Command\s*\(\s*\[\s*(?:ToolsRunMacro|RunAgent)\s*\]\s*;\s*"([^"]+)""#), kind: "agent_run", types: &[Agent], group: 1, db_group: None },
        Rule { re: r(r#"(?i)@DialogBox\s*\(\s*"([^"]+)""#), kind: "form_reference", types: &[Form, Subform], group: 1, db_group: None },
    ]
});
static DB_LOOKUP: LazyLock<Regex> = LazyLock::new(|| re(r#"(?i)@Db(?:Lookup|Column)\s*\(\s*("[^"]*"(?:\s*:\s*"[^"]*")?)\s*;\s*([^;]+?)\s*;\s*"([^"]+)""#));
static FORM_EQ: LazyLock<Regex> = LazyLock::new(|| re(r#"(?i)\bform\s*=\s*((?:"[^"]+"\s*:?\s*)+)"#));
static LITERAL: LazyLock<Regex> = LazyLock::new(|| re(r#""([^"]+)""#));
static LS_USE: LazyLock<Regex> = LazyLock::new(|| re(r#"(?im)^[ \t]*use[ \t]+"([^"]+)""#));
static LS_RULES: LazyLock<Vec<Rule>> = LazyLock::new(|| {
    use DesignType::*;
    vec![
        Rule { re: re(r#"(?i)\.GetView\s*\(\s*"([^"]+)""#), kind: "view_open", types: &[View, Folder], group: 1, db_group: None },
        Rule { re: re(r#"(?i)\.GetAgent\s*\(\s*"([^"]+)""#), kind: "agent_run", types: &[Agent], group: 1, db_group: None },
        Rule { re: re(r#"(?i)\.ComposeDocument\s*\(\s*("[^"]*"\s*,\s*"[^"]*")\s*,\s*"([^"]+)""#), kind: "form_compose", types: &[Form], group: 2, db_group: Some(1) },
    ]
});
static SSJS_VIEW: LazyLock<Regex> = LazyLock::new(|| re(r#"(?i)\.getView\s*\(\s*["']([^"']+)["']"#));

/// Database expressions that name the current database.
fn is_local_db(expr: &str) -> bool {
    matches!(
        expr.to_ascii_lowercase().replace([' ', '\t'], "").as_str(),
        "" | "\"\"" | "\"\":\"\"" | "\"\",\"\"" | "@dbname" | "\"\":@subset(@dbname;-1)" | "@subset(@dbname;-1)" | "\"\":@dbname"
    )
}

fn apply(rules: &[Rule], text: &str, location: &str, out: &mut Vec<Reference>) {
    for rule in rules {
        for c in rule.re.captures_iter(text) {
            let mut r = Reference::new(rule.kind, &c[rule.group], rule.types, location, Some(line_of(text, c.get(0).unwrap().start())), Certainty::Heuristic);
            if let Some(db) = rule.db_group.and_then(|g| c.get(g)).map(|m| m.as_str().trim()).filter(|d| !is_local_db(d)) {
                r.external_database = Some(db.to_string());
            }
            out.push(r);
        }
    }
}

/// `@DbLookup` / `@DbColumn`: class; server:database; view; ... (view name when literal).
fn db_lookups(text: &str, location: &str, out: &mut Vec<Reference>) {
    for c in DB_LOOKUP.captures_iter(text) {
        let db = c[2].trim();
        let local = is_local_db(db);
        let mut r = Reference::new("view_lookup", &c[3], &[DesignType::View, DesignType::Folder], location, Some(line_of(text, c.get(0).unwrap().start())), Certainty::Heuristic);
        if !local {
            r.external_database = Some(db.to_string());
        }
        out.push(r);
    }
}

/// `Form = "A"` and `Form = "A" : "B"` in selection formulas.
fn form_comparisons(text: &str, location: &str, out: &mut Vec<Reference>) {
    for c in FORM_EQ.captures_iter(text) {
        let line = Some(line_of(text, c.get(0).unwrap().start()));
        for l in LITERAL.captures_iter(&c[1]) {
            out.push(Reference::new("form_reference", &l[1], &[DesignType::Form], location, line, Certainty::Heuristic));
        }
    }
}

fn formula_refs(text: &str, location: &str, selection: bool, out: &mut Vec<Reference>) {
    apply(&FORMULA_RULES, text, location, out);
    db_lookups(text, location, out);
    if selection {
        form_comparisons(text, location, out);
    }
}

fn lotusscript_refs(text: &str, location: &str, out: &mut Vec<Reference>) {
    for c in LS_USE.captures_iter(text) {
        out.push(Reference::new("uses_library", &c[1], &[DesignType::ScriptLibrary], location, Some(line_of(text, c.get(0).unwrap().start())), Certainty::Declared));
    }
    apply(&LS_RULES, text, location, out);
    // Formula strings evaluated from LotusScript are not followed.
}

fn ssjs_refs(text: &str, location: &str, out: &mut Vec<Reference>) {
    for c in SSJS_VIEW.captures_iter(text) {
        out.push(Reference::new("view_open", &c[1], &[DesignType::View, DesignType::Folder], location, Some(line_of(text, c.get(0).unwrap().start())), Certainty::Heuristic));
    }
    db_lookups(text, location, out);
}

/// Resource path in an XSP attribute ("/x.css", "x.css") to a design name.
fn resource_name(v: &str) -> Option<String> {
    let v = v.trim();
    if v.is_empty() || v.contains("://") || v.starts_with("#{") || v.starts_with("${") || v.starts_with("//") {
        return None;
    }
    let v = v.trim_start_matches('/');
    let v = v.split(['?', '#']).next().unwrap_or(v);
    (!v.is_empty()).then(|| v.to_string())
}

fn xsp_refs(text: &str, location: &str, out: &mut Vec<Reference>) {
    let Ok(doc) = roxmltree::Document::parse(text) else { return };
    // Namespace prefixes of custom controls (xmlns:xc="http://www.ibm.com/xsp/custom").
    let custom_ns = "http://www.ibm.com/xsp/custom";
    for n in doc.descendants().filter(|n| n.is_element()) {
        let line = Some(doc.text_pos_at(n.range().start).row);
        let tag = n.tag_name();
        if tag.namespace() == Some(custom_ns) && !tag.name().starts_with("this.") {
            out.push(Reference::new("custom_control", &format!("{}.xsp", tag.name()), &[DesignType::CustomControl], location, line, Certainty::Declared));
            continue;
        }
        let attr = |a: &str| n.attribute(a);
        match tag.name() {
            "script" => {
                if let Some(src) = attr("src").and_then(resource_name) {
                    let server = attr("clientSide").map(|v| v == "false").unwrap_or(false) || src.ends_with(".jss");
                    let types: &[DesignType] = if server { &[DesignType::ServerJavascriptLibrary] } else { &[DesignType::JavascriptLibrary, DesignType::FileResource] };
                    out.push(Reference::new("script_resource", &src, types, location, line, Certainty::Declared));
                }
            }
            "styleSheet" => {
                if let Some(h) = attr("href").and_then(resource_name) {
                    out.push(Reference::new("stylesheet", &h, &[DesignType::Stylesheet, DesignType::FileResource], location, line, Certainty::Declared));
                }
            }
            "dominoView" => {
                if let Some(v) = attr("viewName").filter(|v| !v.contains("#{") && !v.contains("${")) {
                    out.push(Reference::new("view_lookup", v, &[DesignType::View, DesignType::Folder], location, line, Certainty::Declared));
                }
            }
            "dominoDocument" => {
                if let Some(f) = attr("formName").filter(|v| !v.contains("#{") && !v.contains("${")) {
                    out.push(Reference::new("form_reference", f, &[DesignType::Form], location, line, Certainty::Declared));
                }
            }
            "image" => {
                if let Some(u) = attr("url").and_then(resource_name) {
                    out.push(Reference::new("image", &u, &[DesignType::ImageResource, DesignType::FileResource], location, line, Certainty::Declared));
                }
            }
            _ => {}
        }
    }
    // SSJS inside computed expressions.
    ssjs_refs(text, location, out);
}

fn theme_refs(text: &str, location: &str, out: &mut Vec<Reference>) {
    let Ok(doc) = roxmltree::Document::parse(text) else { return };
    let root = doc.root_element();
    if let Some(ext) = root.attribute("extends") {
        let mut r = Reference::new("theme_extends", &format!("{ext}.theme"), &[DesignType::Theme], location, Some(1), Certainty::Declared);
        let l = ext.to_ascii_lowercase();
        // Themes shipped with the server's XPages runtime are not design elements.
        if ["webstandard", "notes", "oneui", "bootstrap"].iter().any(|p| l.starts_with(p)) {
            r.external_database = Some("XPages runtime (platform theme)".into());
        }
        out.push(r);
    }
    for n in doc.descendants().filter(|n| n.has_tag_name("href")) {
        if let Some(h) = n.text().and_then(resource_name) {
            let line = Some(doc.text_pos_at(n.range().start).row);
            let content_type = n.parent().and_then(|p| p.children().find(|c| c.has_tag_name("content-type"))).and_then(|c| c.text()).unwrap_or("");
            let r = if content_type.contains("javascript") || h.ends_with(".js") {
                Reference::new("script_resource", &h, &[DesignType::JavascriptLibrary, DesignType::FileResource], location, line, Certainty::Declared)
            } else {
                Reference::new("stylesheet", &h, &[DesignType::Stylesheet, DesignType::FileResource], location, line, Certainty::Declared)
            };
            out.push(r);
        }
    }
}

/// References found in the source units of an element.
pub fn from_units(units: &[Unit], design_type: DesignType) -> Vec<Reference> {
    let mut out = Vec::new();
    for u in units {
        let Content::Text(t) = &u.content else { continue };
        match u.language.as_str() {
            "lotusscript" => lotusscript_refs(t, &u.id, &mut out),
            "formula" => formula_refs(t, &u.id, u.id.ends_with("code[selection]"), &mut out),
            "server_javascript" => ssjs_refs(t, &u.id, &mut out),
            "xsp" => xsp_refs(t, &u.id, &mut out),
            "xml" if design_type == DesignType::Theme => theme_refs(t, &u.id, &mut out),
            _ => {}
        }
    }
    out
}

/// Structural references in Designer DXL (forms, subforms, pages, views, outlines, ...).
pub fn from_dxl(dxl: &str) -> Vec<Reference> {
    let mut out = Vec::new();
    let Ok(doc) = roxmltree::Document::parse(dxl) else { return out };
    let replica = doc.root_element().attribute("replicaid").unwrap_or("");
    for n in doc.descendants().filter(|n| n.is_element()) {
        let tag = n.tag_name().name();
        let name = n.attribute("name").filter(|s| !s.is_empty());
        let (kind, target, types): (&str, String, &[DesignType]) = match (tag, name) {
            ("subformref", Some(nm)) => ("subform", nm.into(), &[DesignType::Subform]),
            ("sharedfieldref", Some(nm)) => ("shared_field", nm.into(), &[DesignType::SharedField]),
            ("sharedcolumnref", Some(nm)) => ("shared_column", nm.into(), &[DesignType::SharedColumn]),
            ("embeddedview", Some(nm)) => ("embedded_view", nm.into(), &[DesignType::View, DesignType::Folder]),
            ("imageref", Some(nm)) => ("image", nm.into(), &[DesignType::ImageResource]),
            ("embeddedoutline", _) => match n.attribute("outline").or(name) {
                Some(nm) => ("embedded_outline", nm.into(), &[DesignType::Outline]),
                None => continue,
            },
            ("sharedactionref", _) => match n.attribute("id") {
                Some(id) => {
                    let title = n.children().find(|c| c.has_tag_name("action")).and_then(|a| a.attribute("title")).unwrap_or("");
                    let t = if title.is_empty() { format!("shared action #{id}") } else { format!("{title} (shared action #{id})") };
                    ("shared_action", t, &[DesignType::SharedAction])
                }
                None => continue,
            },
            _ => continue,
        };
        let line = Some(doc.text_pos_at(n.range().start).row);
        let mut r = Reference::new(kind, &target, types, &format!("dxl {tag}"), line, Certainty::Declared);
        // `database` names a replica; this database's own replica ID means "here".
        if let Some(db) = n.attribute("database").filter(|d| !d.eq_ignore_ascii_case(replica)) {
            r.external_database = Some(db.to_string());
        }
        out.push(r);
    }
    out
}

/// Name index of a database's design elements for resolving references.
pub struct Index<'a> {
    by_name: HashMap<(DesignType, String), Vec<&'a DesignEntry>>,
    by_type: HashMap<DesignType, Vec<&'a DesignEntry>>,
}

fn key(s: &str) -> String {
    s.trim().to_lowercase()
}

impl<'a> Index<'a> {
    pub fn new(elements: &'a [DesignEntry]) -> Self {
        let mut by_name: HashMap<(DesignType, String), Vec<&DesignEntry>> = HashMap::new();
        let mut by_type: HashMap<DesignType, Vec<&DesignEntry>> = HashMap::new();
        for e in elements {
            by_type.entry(e.design_type).or_default().push(e);
            for n in std::iter::once(&e.name).chain(e.aliases.iter()) {
                by_name.entry((e.design_type, key(n))).or_default().push(e);
            }
        }
        Index { by_name, by_type }
    }

    /// Fills `resolved` when the name identifies exactly one element of an allowed type.
    pub fn resolve(&self, r: &mut Reference) {
        if r.external_database.is_some() {
            return;
        }
        let mut hits: Vec<&DesignEntry> = Vec::new();
        for t in &r.target_types {
            if let Some(v) = self.by_name.get(&(*t, key(&r.target))) {
                hits.extend(v.iter().copied());
            }
        }
        // Shared actions are referenced by number; a database has one shared-actions note.
        if hits.is_empty() && r.target_types == [DesignType::SharedAction] {
            if let Some([only]) = self.by_type.get(&DesignType::SharedAction).map(Vec::as_slice) {
                hits.push(only);
            }
        }
        // Script libraries are addressed as "/name.jss" or "/name.js" but named without it.
        if hits.is_empty() {
            let lower = key(&r.target);
            for (t, ext) in [(DesignType::ServerJavascriptLibrary, ".jss"), (DesignType::JavascriptLibrary, ".js")] {
                if let Some(stem) = lower.strip_suffix(ext).filter(|_| r.target_types.contains(&t)) {
                    if let Some(v) = self.by_name.get(&(t, stem.to_string())) {
                        hits.extend(v.iter().copied());
                    }
                }
            }
        }
        hits.dedup_by(|a, b| a.unid == b.unid);
        if let [e] = hits.as_slice() {
            r.resolved = Some(Resolved { unid: e.unid.clone(), name: e.name.clone(), design_type: e.design_type });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::design::source::Storage;

    fn unit(lang: &str, id: &str, text: &str) -> Unit {
        Unit { id: id.into(), location: id.into(), language: lang.into(), storage: Storage::Dxl { path: id.into() }, content: Content::Text(text.into()) }
    }

    #[test]
    fn formulas() {
        let u = unit(
            "formula",
            "code[selection]",
            "SELECT Form = \"Main Topic\" : \"Response\";\n@DbLookup(\"\":\"NoCache\"; \"\"; \"(Lookup)\"; key; 2);\n@DbColumn(\"\"; \"srv\":\"other.nsf\"; \"People\"; 1);\n@Command([Compose]; \"Memo\");\n@Command([Compose]; @MailDbName; \"Bookmark\");\n@Command([Compose]; \"\":\"\"; \"Local\")",
        );
        let r = from_units(&[u], DesignType::View);
        let k: Vec<(&str, &str, u32, bool)> = r.iter().map(|r| (r.kind.as_str(), r.target.as_str(), r.line.unwrap(), r.external_database.is_some())).collect();
        assert!(k.contains(&("form_compose", "Memo", 4, false)));
        assert!(k.contains(&("form_compose", "Bookmark", 5, true)));
        assert!(k.contains(&("form_compose", "Local", 6, false)));
        assert!(k.contains(&("view_lookup", "(Lookup)", 2, false)));
        assert!(k.contains(&("view_lookup", "People", 3, true)));
        assert!(k.contains(&("form_reference", "Main Topic", 1, false)));
        assert!(k.contains(&("form_reference", "Response", 1, false)));
    }

    #[test]
    fn script_and_xsp() {
        let ls = unit("lotusscript", "source", "Option Public\nUse \"DiscussionRoutines\"\nSet v = db.GetView(\"($All)\")");
        let xsp = unit(
            "xsp",
            "source",
            "<xp:view xmlns:xp=\"http://www.ibm.com/xsp/core\" xmlns:xc=\"http://www.ibm.com/xsp/custom\">\n<xp:this.resources><xp:script src=\"/xpServerSide.jss\" clientSide=\"false\"/><xp:styleSheet href=\"/blue.css\"/></xp:this.resources>\n<xc:actionsBar/>\n<xp:dominoView var=\"v\" viewName=\"xpAllDocuments\"/>\n</xp:view>",
        );
        let r = from_units(&[ls, xsp], DesignType::Xpage);
        let k: Vec<(&str, &str)> = r.iter().map(|r| (r.kind.as_str(), r.target.as_str())).collect();
        assert!(k.contains(&("uses_library", "DiscussionRoutines")));
        assert!(k.contains(&("view_open", "($All)")));
        assert!(k.contains(&("script_resource", "xpServerSide.jss")));
        assert!(k.contains(&("stylesheet", "blue.css")));
        assert!(k.contains(&("custom_control", "actionsBar.xsp")));
        assert!(k.contains(&("view_lookup", "xpAllDocuments")));
    }

    #[test]
    fn dxl_refs() {
        let d = "<form xmlns='http://www.lotus.com/dxl' name='F' replicaid='ABC'><body><richtext><par><subformref name='Header'/><sharedfieldref name='From'/><imageref name='a.gif'/><imageref database='XYZ' name='b.gif'/></par></richtext></body><actionbar><sharedactionref id='3'><action title='Edit'/></sharedactionref></actionbar></form>";
        let r = from_dxl(d);
        let k: Vec<(&str, &str, bool)> = r.iter().map(|r| (r.kind.as_str(), r.target.as_str(), r.external_database.is_some())).collect();
        assert_eq!(k, vec![("subform", "Header", false), ("shared_field", "From", false), ("image", "a.gif", false), ("image", "b.gif", true), ("shared_action", "Edit (shared action #3)", false)]);
    }
}
