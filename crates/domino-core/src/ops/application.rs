//! Application-wide analysis: inventory, design summary, dependency graph, source search,
//! validation, compilation and field usage across all design elements of a database.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::database::{Database, DatabaseIdentity};
use crate::design::compile::{CompileState, Diagnostic};
use crate::design::deps::{self, Certainty, Index, Reference};
use crate::design::element::{self, DesignEntry};
use crate::design::source::Unit;
use crate::design::structure::{self, AgentStructure};
use crate::design::{fields, DesignType};
use crate::dxl::{ExportFormat, Exporter};
use crate::error::{DominoError, ErrorCode, Result};
use crate::note::Note;
use crate::{Access, Session};

use super::analysis::{self, clip, scope, Brief, SearchArgs, SearchResult, Unreadable};
use super::design::open_full;
use super::source::{check_loaded, compile_element, ls_uses, text_of, units, validate_loaded, Problem};

fn yes() -> bool {
    true
}

/// One element read for analysis: its full note, source units and Designer DXL.
struct Loaded {
    note: Note,
    units: Vec<Unit>,
    dxl: Option<String>,
}

fn load(s: &Session, db: &Database, e: &DesignEntry) -> Result<Loaded> {
    let note = open_full(db, e)?;
    let (units, mut dxl) = units(s, db, &note, e)?;
    // Agents with native code skip DXL; their trigger and schedule only show there.
    if dxl.is_none() && e.design_type == DesignType::Agent {
        dxl = Some(Exporter::new(ExportFormat::Dxl, s.config.max_content_bytes.max(16 << 20))?.export_note(&note)?);
    }
    Ok(Loaded { note, units, dxl })
}

fn unreadable(e: &DesignEntry, err: DominoError) -> Unreadable {
    Unreadable { element: e.into(), code: err.code, message: err.message }
}

fn references_of(e: &DesignEntry, l: &Loaded) -> Vec<Reference> {
    let mut refs = deps::from_units(&l.units, e.design_type);
    if let Some(d) = &l.dxl {
        refs.extend(deps::from_dxl(d));
    }
    refs
}

fn type_counts(elements: &[DesignEntry]) -> BTreeMap<String, usize> {
    let mut m = BTreeMap::new();
    for e in elements {
        *m.entry(e.design_type.as_str().to_string()).or_insert(0) += 1;
    }
    m
}

fn library_names(all: &[DesignEntry]) -> Vec<String> {
    all.iter().filter(|e| matches!(e.design_type, DesignType::ScriptLibrary | DesignType::JavaLibrary)).flat_map(|l| std::iter::once(l.name.clone()).chain(l.aliases.iter().cloned())).collect()
}

const ANALYSIS_LIMITS: &[&str] = &[
    "references are found syntactically; names computed at run time are not resolved",
    "heuristic references are string literals in code that look like design names",
    "references from documents and from other databases to this design are not included",
];

// ---------------------------------------------------------------------------------------------
// application_get_design_summary
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SummaryArgs {
    pub database_path: String,
    /// List element names per type (default true).
    #[serde(default = "yes")]
    pub include_names: bool,
    /// At most this many names per type (default 200).
    pub max_names_per_type: Option<usize>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct TypeSummary {
    pub design_type: DesignType,
    pub count: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub names: Vec<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub names_truncated: bool,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct DesignSummary {
    pub database: DatabaseIdentity,
    pub total_elements: usize,
    pub by_type: Vec<TypeSummary>,
    /// Elements per code language (lotusscript, formula, java, javascript, ...).
    pub languages: BTreeMap<String, usize>,
    /// Elements per template they inherit from (`$Class`).
    pub inherited_from: BTreeMap<String, usize>,
    pub prohibit_design_refresh: usize,
    pub hidden_from_notes: usize,
    pub hidden_from_web: usize,
}

pub fn design_summary(s: &mut Session, a: SummaryArgs) -> Result<DesignSummary> {
    let max = a.max_names_per_type.unwrap_or(200);
    s.with_db(&a.database_path, Access::Read, |_, db| {
        let all = element::enumerate(db, &[])?;
        let mut by_type: Vec<TypeSummary> = Vec::new();
        for t in DesignType::ALL.iter().chain([&DesignType::Other]) {
            let mut names: Vec<String> = all.iter().filter(|e| e.design_type == *t).map(|e| e.name.clone()).collect();
            if names.is_empty() {
                continue;
            }
            names.sort_by_key(|n| n.to_lowercase());
            let count = names.len();
            let names_truncated = a.include_names && count > max;
            names.truncate(if a.include_names { max } else { 0 });
            by_type.push(TypeSummary { design_type: *t, count, names, names_truncated });
        }
        let mut languages = BTreeMap::new();
        let mut inherited_from = BTreeMap::new();
        for e in &all {
            if let Some(l) = &e.language {
                *languages.entry(l.clone()).or_insert(0) += 1;
            }
            if let Some(c) = &e.inherits_from {
                *inherited_from.entry(c.clone()).or_insert(0) += 1;
            }
        }
        Ok(DesignSummary {
            database: db.identity()?,
            total_elements: all.len(),
            by_type,
            languages,
            inherited_from,
            prohibit_design_refresh: all.iter().filter(|e| e.prohibit_design_refresh).count(),
            hidden_from_notes: all.iter().filter(|e| e.hidden_from_notes).count(),
            hidden_from_web: all.iter().filter(|e| e.hidden_from_web).count(),
        })
    })
}

// ---------------------------------------------------------------------------------------------
// application_analyze
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnalyzeArgs {
    pub database_path: String,
    /// Limit to these design types (default: all except xsp_properties).
    #[serde(default)]
    pub design_types: Vec<DesignType>,
    /// List the fields of forms, subforms and pages (default true).
    #[serde(default = "yes")]
    pub include_fields: bool,
    /// List the columns of views and folders (default true).
    #[serde(default = "yes")]
    pub include_columns: bool,
    /// Check formula syntax and compile LotusScript in memory to report compilation problems
    /// (nothing is saved; default true).
    #[serde(default = "yes")]
    pub check_compilation: bool,
    /// Count heuristic references (string literals that look like design names) in the
    /// dependency overview (default true).
    #[serde(default = "yes")]
    pub include_heuristic: bool,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct FieldBrief {
    pub name: String,
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub field_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub allow_multi_values: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub shared: bool,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct FormInventory {
    pub element: Brief,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub form_type: Option<String>,
    pub field_count: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<FieldBrief>,
    /// Inserted subforms; a computed subform is shown as `(computed) <formula>`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub subforms: Vec<String>,
    /// Form events that have code.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<String>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ColumnBrief {
    pub index: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub formula: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sort: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub categorized: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub shared: bool,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ViewInventory {
    pub element: Brief,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selection_formula: Option<String>,
    pub column_count: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub columns: Vec<ColumnBrief>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct AgentInventory {
    pub element: Brief,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(flatten)]
    pub agent: AgentStructure,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct LibraryInventory {
    pub element: Brief,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// Libraries named in LotusScript `Use` statements.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub uses: Vec<String>,
    /// Subs, functions, classes and properties (LotusScript) or functions (JavaScript).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub modules: Vec<String>,
    pub lines: usize,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct XpageInventory {
    pub element: Brief,
    /// Declared references by kind (custom_control, script_resource, stylesheet, view_lookup,
    /// form_reference, image).
    pub references: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ResourceInventory {
    pub element: Brief,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct MissingReference {
    pub element: Brief,
    pub kind: String,
    pub target: String,
    /// First occurrence.
    pub location: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    pub certainty: Certainty,
    /// How often the element refers to the missing target.
    pub occurrences: usize,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct Referenced {
    pub element: Brief,
    /// Distinct elements referring to it.
    pub referenced_by: usize,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct DependencyOverview {
    pub total: usize,
    pub declared: usize,
    pub heuristic: usize,
    pub resolved: usize,
    pub external: usize,
    /// Database expressions of references into other databases.
    pub external_databases: Vec<String>,
    /// References whose target does not exist in this database.
    pub missing: Vec<MissingReference>,
    /// The most referenced elements (at most 20).
    pub most_referenced: Vec<Referenced>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct CompileProblem {
    pub element: Brief,
    /// lotusscript or formula.
    pub kind: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<u32>,
}

#[derive(Debug, Default, Serialize, schemars::JsonSchema)]
pub struct CompilationOverview {
    /// Elements with code that was checked.
    pub checked: usize,
    pub compiled: usize,
    pub failed: usize,
    /// Elements with code that has no native compiler (XPages, Java).
    pub unsupported: usize,
    pub problems: Vec<CompileProblem>,
    pub note: String,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct Analysis {
    pub database: DatabaseIdentity,
    pub element_count: usize,
    pub counts: BTreeMap<String, usize>,
    pub forms: Vec<FormInventory>,
    pub views: Vec<ViewInventory>,
    pub agents: Vec<AgentInventory>,
    pub script_libraries: Vec<LibraryInventory>,
    pub xpages: Vec<XpageInventory>,
    pub custom_controls: Vec<XpageInventory>,
    pub resources: Vec<ResourceInventory>,
    /// Elements of other types (framesets, outlines, shared elements, ...).
    pub other_elements: Vec<Brief>,
    pub dependencies: DependencyOverview,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compilation: Option<CompilationOverview>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unreadable: Vec<Unreadable>,
    pub limitations: Vec<String>,
}

static JS_FUNCTION: std::sync::LazyLock<regex::Regex> =
    std::sync::LazyLock::new(|| regex::Regex::new(r"(?m)(?:^|[^.\w])function\s+([A-Za-z_$][\w$]*)\s*\(|([A-Za-z_$][\w$.]*)\s*[:=]\s*function\s*\(").unwrap());

fn form_inventory(e: &DesignEntry, dxl: &str, include_fields: bool) -> Result<FormInventory> {
    let f = structure::form(dxl)?;
    Ok(FormInventory {
        element: e.into(),
        aliases: e.aliases.clone(),
        form_type: f.form_type,
        field_count: f.fields.len(),
        fields: if include_fields {
            f.fields.into_iter().map(|x| FieldBrief { name: x.name, field_type: x.field_type, kind: x.kind, allow_multi_values: x.allow_multi_values, shared: x.shared }).collect()
        } else {
            vec![]
        },
        subforms: f.subforms.into_iter().map(|s| s.name.unwrap_or_else(|| format!("(computed) {}", s.computed_formula.unwrap_or_default()))).collect(),
        events: f.events.into_iter().filter(|c| !c.text.trim().is_empty()).map(|c| c.event).collect(),
    })
}

fn view_inventory(e: &DesignEntry, dxl: &str, include_columns: bool) -> Result<ViewInventory> {
    let v = structure::view(dxl)?;
    Ok(ViewInventory {
        element: e.into(),
        aliases: e.aliases.clone(),
        selection_formula: v.selection_formula,
        column_count: v.columns.len(),
        columns: if include_columns {
            v.columns
                .into_iter()
                .map(|c| ColumnBrief {
                    index: c.index,
                    title: c.title,
                    field: if c.shared { c.item_name.map(|n| format!("(shared column) {n}")) } else { c.field },
                    formula: c.formula.map(|f| clip(&f.replace(['\r', '\n'], " "), 0, 0)),
                    sort: c.sort,
                    categorized: c.categorized,
                    hidden: c.hidden,
                    shared: c.shared,
                })
                .collect()
        } else {
            vec![]
        },
    })
}

fn library_inventory(e: &DesignEntry, units: &[Unit]) -> LibraryInventory {
    let mut uses = Vec::new();
    let mut modules = Vec::new();
    let mut lines = 0;
    for u in units {
        let Some(t) = text_of(u) else { continue };
        lines += t.lines().count();
        match u.language.as_str() {
            "lotusscript" => {
                let o = structure::lotusscript_outline(t);
                uses.extend(o.uses);
                modules.extend(o.modules.into_iter().map(|m| match m.class {
                    Some(c) => format!("{} {}.{}", m.kind, c, m.name),
                    None => format!("{} {}", m.kind, m.name),
                }));
            }
            "javascript" | "server_javascript" => {
                modules.extend(JS_FUNCTION.captures_iter(t).filter_map(|c| c.get(1).or(c.get(2)).map(|m| format!("function {}", m.as_str()))));
            }
            _ => {}
        }
    }
    LibraryInventory { element: e.into(), language: e.language.clone(), uses, modules, lines }
}

fn xpage_inventory(e: &DesignEntry, refs: &[Reference]) -> XpageInventory {
    let mut m: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for r in refs.iter().filter(|r| r.certainty == Certainty::Declared) {
        let v = m.entry(r.kind.clone()).or_default();
        if !v.contains(&r.target) {
            v.push(r.target.clone());
        }
    }
    XpageInventory { element: e.into(), references: m }
}

fn resource_inventory(e: &DesignEntry, note: &Note) -> ResourceInventory {
    ResourceInventory {
        element: e.into(),
        file_name: note.get_text("$FileNames", "|").filter(|s| !s.is_empty()),
        mime_type: note.get_text("$MimeType", "|").filter(|s| !s.is_empty()),
        size: note.get_text("$FileSize", "|").and_then(|s| s.trim().parse::<f64>().ok()).map(|n| n as u64),
    }
}

fn compile_problems(e: &DesignEntry, c: &super::source::Checked, out: &mut Vec<CompileProblem>) {
    let push = |kind: &str, d: &Diagnostic, out: &mut Vec<CompileProblem>| {
        out.push(CompileProblem { element: e.into(), kind: kind.into(), message: d.message.clone(), location: d.location.clone(), line: d.line, column: d.column })
    };
    for d in &c.lotusscript.diagnostics {
        push("lotusscript", d, out);
    }
    if c.lotusscript.status == CompileState::Failed && c.lotusscript.diagnostics.is_empty() {
        out.push(CompileProblem { element: e.into(), kind: "lotusscript".into(), message: c.lotusscript.native_message.clone().unwrap_or_else(|| "LotusScript compilation failed".into()), location: None, line: None, column: None });
    }
    for d in &c.formulas.errors {
        push("formula", d, out);
    }
}

pub fn analyze(s: &mut Session, a: AnalyzeArgs) -> Result<Analysis> {
    s.with_db(&a.database_path, Access::Read, |s, db| {
        let all = element::enumerate(db, &[])?;
        let index = Index::new(&all);
        let elements = scope(db, &a.design_types)?;
        let mut out = Analysis {
            database: db.identity()?,
            element_count: elements.len(),
            counts: type_counts(&elements),
            forms: vec![],
            views: vec![],
            agents: vec![],
            script_libraries: vec![],
            xpages: vec![],
            custom_controls: vec![],
            resources: vec![],
            other_elements: vec![],
            dependencies: DependencyOverview { total: 0, declared: 0, heuristic: 0, resolved: 0, external: 0, external_databases: vec![], missing: vec![], most_referenced: vec![] },
            compilation: a.check_compilation.then(|| CompilationOverview {
                note: "formulas were syntax-checked and LotusScript compiled in memory; nothing was saved. Elements using script libraries were compiled against the libraries' stored object code".into(),
                ..Default::default()
            }),
            unreadable: vec![],
            limitations: ANALYSIS_LIMITS.iter().map(|s| s.to_string()).collect(),
        };
        let mut referenced: HashMap<String, HashSet<String>> = HashMap::new();
        let mut externals = std::collections::BTreeSet::new();
        // Shared field definitions by lower-case name: (type, kind, multi-value).
        let mut shared_fields: HashMap<String, (Option<String>, Option<String>, bool)> = HashMap::new();
        for e in &elements {
            let l = match load(s, db, e) {
                Ok(l) => l,
                Err(err) => {
                    out.unreadable.push(unreadable(e, err));
                    continue;
                }
            };
            let mut refs = references_of(e, &l);
            if !a.include_heuristic {
                refs.retain(|r| r.certainty == Certainty::Declared);
            }
            for r in refs.iter_mut() {
                index.resolve(r);
            }
            let dep = &mut out.dependencies;
            dep.total += refs.len();
            for r in &refs {
                match r.certainty {
                    Certainty::Declared => dep.declared += 1,
                    Certainty::Heuristic => dep.heuristic += 1,
                }
                if let Some(x) = &r.external_database {
                    dep.external += 1;
                    externals.insert(x.clone());
                } else if let Some(t) = &r.resolved {
                    dep.resolved += 1;
                    if t.unid != e.unid {
                        referenced.entry(t.unid.clone()).or_default().insert(e.unid.clone());
                    }
                } else if let Some(m) = dep.missing.iter_mut().find(|m| m.element.unid == e.unid && m.kind == r.kind && m.target.eq_ignore_ascii_case(&r.target)) {
                    m.occurrences += 1;
                    if r.certainty == Certainty::Declared {
                        m.certainty = Certainty::Declared;
                    }
                } else {
                    dep.missing.push(MissingReference { element: e.into(), kind: r.kind.clone(), target: r.target.clone(), location: r.location.clone(), line: r.line, certainty: r.certainty, occurrences: 1 });
                }
            }
            let inventory = (|| -> Result<()> {
                match e.design_type {
                    DesignType::Form | DesignType::Subform | DesignType::Page => {
                        if let Some(d) = &l.dxl {
                            out.forms.push(form_inventory(e, d, a.include_fields)?);
                        }
                    }
                    DesignType::View | DesignType::Folder => {
                        if let Some(d) = &l.dxl {
                            out.views.push(view_inventory(e, d, a.include_columns)?);
                        }
                    }
                    DesignType::Agent => {
                        if let Some(d) = &l.dxl {
                            out.agents.push(AgentInventory { element: e.into(), aliases: e.aliases.clone(), language: e.language.clone(), agent: structure::agent(d)? });
                        }
                    }
                    DesignType::SharedField => {
                        if let Some(d) = &l.dxl {
                            for f in structure::form(d)?.fields {
                                shared_fields.insert(f.name.to_lowercase(), (f.field_type, f.kind, f.allow_multi_values));
                            }
                        }
                        out.other_elements.push(e.into());
                    }
                    DesignType::ScriptLibrary | DesignType::JavascriptLibrary | DesignType::ServerJavascriptLibrary | DesignType::JavaLibrary => out.script_libraries.push(library_inventory(e, &l.units)),
                    DesignType::Xpage => out.xpages.push(xpage_inventory(e, &refs)),
                    DesignType::CustomControl => out.custom_controls.push(xpage_inventory(e, &refs)),
                    DesignType::FileResource | DesignType::ImageResource | DesignType::Stylesheet | DesignType::Theme | DesignType::JavaResource => out.resources.push(resource_inventory(e, &l.note)),
                    _ => out.other_elements.push(e.into()),
                }
                Ok(())
            })();
            if let Err(err) = inventory {
                out.unreadable.push(unreadable(e, err));
            }
            if let Some(c) = out.compilation.as_mut() {
                let checked = check_loaded(db, &l.note, e, &l.units);
                match checked.status() {
                    CompileState::NotApplicable => continue,
                    CompileState::Compiled => c.compiled += 1,
                    CompileState::Failed => c.failed += 1,
                    _ => c.unsupported += 1,
                }
                c.checked += 1;
                compile_problems(e, &checked, &mut c.problems);
            }
        }
        out.dependencies.external_databases = externals.into_iter().collect();
        for f in out.forms.iter_mut().flat_map(|f| f.fields.iter_mut()).filter(|f| f.shared && f.field_type.is_none()) {
            if let Some((t, k, m)) = shared_fields.get(&f.name.to_lowercase()) {
                f.field_type = t.clone();
                f.kind = k.clone();
                f.allow_multi_values = *m;
            }
        }
        let mut most: Vec<(&String, usize)> = referenced.iter().map(|(k, v)| (k, v.len())).collect();
        most.sort_by(|x, y| y.1.cmp(&x.1).then_with(|| x.0.cmp(y.0)));
        out.dependencies.most_referenced = most
            .into_iter()
            .take(20)
            .filter_map(|(unid, n)| all.iter().find(|e| &e.unid == unid).map(|e| Referenced { element: e.into(), referenced_by: n }))
            .collect();
        Ok(out)
    })
}

// ---------------------------------------------------------------------------------------------
// application_get_dependency_graph
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GraphFormat {
    #[default]
    Json,
    Mermaid,
    Dot,
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GraphArgs {
    pub database_path: String,
    /// Only follow references from these design types (default: all except xsp_properties).
    #[serde(default)]
    pub design_types: Vec<DesignType>,
    /// Include heuristic references (default true; drawn dashed in text formats).
    #[serde(default = "yes")]
    pub include_heuristic: bool,
    /// Include nodes for missing targets and other databases (default true).
    #[serde(default = "yes")]
    pub include_unresolved: bool,
    /// json (nodes and edges only, default), mermaid or dot (adds a `text` rendering).
    #[serde(default)]
    pub format: GraphFormat,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct GraphNode {
    pub id: String,
    pub label: String,
    /// element, missing or external.
    pub node_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub design_type: Option<DesignType>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unid: Option<String>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct GraphEdge {
    pub from: String,
    pub to: String,
    pub kind: String,
    pub certainty: Certainty,
    /// How many references this edge stands for.
    pub count: usize,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct DependencyGraph {
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
    pub scanned_elements: usize,
    /// Elements in scope without any reference in or out (not listed as nodes).
    pub isolated_elements: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unreadable: Vec<Unreadable>,
    pub limitations: Vec<String>,
}

fn mermaid_label(s: &str) -> String {
    s.replace('"', "#quot;").replace(['\r', '\n'], " ")
}

fn dot_label(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"").replace(['\r', '\n'], " ")
}

fn render(g: &DependencyGraph, format: GraphFormat) -> Option<String> {
    use std::fmt::Write;
    let mut t = String::new();
    match format {
        GraphFormat::Json => return None,
        GraphFormat::Mermaid => {
            t.push_str("graph LR\n");
            for n in &g.nodes {
                let shape = match n.node_type.as_str() {
                    "missing" => ("{{", "}}"),
                    "external" => ("[(", ")]"),
                    _ => ("[", "]"),
                };
                let _ = writeln!(t, "  {}{}\"{}\"{}", n.id, shape.0, mermaid_label(&n.label), shape.1);
            }
            for e in &g.edges {
                let arrow = if e.certainty == Certainty::Heuristic { "-.->" } else { "-->" };
                let _ = writeln!(t, "  {} {}|{}| {}", e.from, arrow, mermaid_label(&e.kind), e.to);
            }
        }
        GraphFormat::Dot => {
            t.push_str("digraph design {\n  rankdir=LR;\n  node [shape=box];\n");
            for n in &g.nodes {
                let style = match n.node_type.as_str() {
                    "missing" => ", style=dashed, color=red",
                    "external" => ", shape=cylinder",
                    _ => "",
                };
                let _ = writeln!(t, "  {} [label=\"{}\"{}];", n.id, dot_label(&n.label), style);
            }
            for e in &g.edges {
                let style = if e.certainty == Certainty::Heuristic { ", style=dashed" } else { "" };
                let _ = writeln!(t, "  {} -> {} [label=\"{}\"{}];", e.from, e.to, dot_label(&e.kind), style);
            }
            t.push_str("}\n");
        }
    }
    Some(t)
}

pub fn dependency_graph(s: &mut Session, a: GraphArgs) -> Result<DependencyGraph> {
    s.with_db(&a.database_path, Access::Read, |s, db| {
        let all = element::enumerate(db, &[])?;
        let index = Index::new(&all);
        let elements = scope(db, &a.design_types)?;
        let mut unreadable_list = Vec::new();
        // Node ids are assigned in order of first appearance; keys are UNIDs or synthetic keys.
        let mut ids: HashMap<String, String> = HashMap::new();
        let mut nodes: Vec<GraphNode> = Vec::new();
        let mut edge_counts: BTreeMap<(String, String, String, bool), usize> = BTreeMap::new();
        let mut node_id = |key: String, make: &dyn Fn(String) -> GraphNode, nodes: &mut Vec<GraphNode>| -> String {
            if let Some(id) = ids.get(&key) {
                return id.clone();
            }
            let id = format!("n{}", nodes.len() + 1);
            nodes.push(make(id.clone()));
            ids.insert(key, id.clone());
            id
        };
        let element_node = |e: &DesignEntry| {
            let e = e.clone();
            move |id: String| GraphNode { id, label: format!("{}: {}", e.design_type, e.name), node_type: "element".into(), design_type: Some(e.design_type), unid: Some(e.unid.clone()) }
        };
        for e in &elements {
            let l = match load(s, db, e) {
                Ok(l) => l,
                Err(err) => {
                    unreadable_list.push(unreadable(e, err));
                    continue;
                }
            };
            for mut r in references_of(e, &l) {
                if !a.include_heuristic && r.certainty == Certainty::Heuristic {
                    continue;
                }
                index.resolve(&mut r);
                let to = if let Some(x) = &r.external_database {
                    if !a.include_unresolved {
                        continue;
                    }
                    let label = format!("{x}: {}", r.target);
                    node_id(format!("external:{label}"), &|id| GraphNode { id, label: label.clone(), node_type: "external".into(), design_type: None, unid: None }, &mut nodes)
                } else if let Some(t) = &r.resolved {
                    if t.unid == e.unid {
                        continue;
                    }
                    match all.iter().find(|x| x.unid == t.unid) {
                        Some(target) => node_id(t.unid.clone(), &element_node(target), &mut nodes),
                        None => continue,
                    }
                } else {
                    if !a.include_unresolved {
                        continue;
                    }
                    let label = format!("missing {}: {}", r.kind, r.target);
                    node_id(format!("missing:{}:{}", r.kind, r.target.to_lowercase()), &|id| GraphNode { id, label: label.clone(), node_type: "missing".into(), design_type: None, unid: None }, &mut nodes)
                };
                let from = node_id(e.unid.clone(), &element_node(e), &mut nodes);
                *edge_counts.entry((from, to, r.kind.clone(), r.certainty == Certainty::Heuristic)).or_insert(0) += 1;
            }
        }
        let edges: Vec<GraphEdge> = edge_counts
            .into_iter()
            .map(|((from, to, kind, heuristic), count)| GraphEdge { from, to, kind, certainty: if heuristic { Certainty::Heuristic } else { Certainty::Declared }, count })
            .collect();
        let connected: HashSet<&str> = nodes.iter().filter_map(|n| n.unid.as_deref()).collect();
        let isolated = elements.iter().filter(|e| !connected.contains(e.unid.as_str())).count();
        let mut g = DependencyGraph { nodes, edges, scanned_elements: elements.len(), isolated_elements: isolated, text: None, unreadable: unreadable_list, limitations: ANALYSIS_LIMITS.iter().map(|s| s.to_string()).collect() };
        g.text = render(&g, a.format);
        Ok(g)
    })
}

// ---------------------------------------------------------------------------------------------
// application_search_source
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AppSearchArgs {
    pub database_path: String,
    /// Text to find (a regular expression when `regex` is true).
    pub search: String,
    #[serde(default)]
    pub regex: bool,
    #[serde(default)]
    pub case_sensitive: bool,
    /// Limit to these design types (default: all except xsp_properties).
    #[serde(default)]
    pub design_types: Vec<DesignType>,
    /// Limit to source units in these languages (lotusscript, formula, javascript,
    /// server_javascript, xsp, css, xml, java, ...).
    #[serde(default)]
    pub languages: Vec<String>,
    /// Return surrounding lines with each match (default false).
    #[serde(default)]
    pub include_context: bool,
    /// Lines of context before and after each match when include_context is set (default 2,
    /// at most 10).
    pub context_lines: Option<usize>,
    /// Also match element names, aliases and comments (default false).
    #[serde(default)]
    pub search_names: bool,
    /// Maximum source matches (default 200, at most 2000).
    pub max_results: Option<usize>,
}

pub fn search_source(s: &mut Session, a: AppSearchArgs) -> Result<SearchResult> {
    analysis::search(
        s,
        SearchArgs {
            database_path: a.database_path,
            query: a.search,
            regex: a.regex,
            case_sensitive: a.case_sensitive,
            design_types: a.design_types,
            languages: a.languages,
            search_names: a.search_names,
            max_results: a.max_results,
            context_lines: if a.include_context { a.context_lines.unwrap_or(2) } else { 0 },
        },
    )
}

// ---------------------------------------------------------------------------------------------
// application_validate_design
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AppValidateArgs {
    pub database_path: String,
    /// Limit to these design types (default: all except xsp_properties).
    #[serde(default)]
    pub design_types: Vec<DesignType>,
    /// Report warnings as well as errors (default true).
    #[serde(default = "yes")]
    pub include_warnings: bool,
    /// Check that declared references (subforms, shared fields and columns, custom controls,
    /// resources, ...) exist in this database (default true).
    #[serde(default = "yes")]
    pub check_references: bool,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ElementProblems {
    pub element: Brief,
    pub valid: bool,
    pub compilation: CompileState,
    pub problems: Vec<Problem>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct AppValidateResult {
    pub checked: usize,
    pub valid: usize,
    pub invalid: usize,
    pub errors: usize,
    pub warnings: usize,
    /// Elements with problems.
    pub elements: Vec<ElementProblems>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unreadable: Vec<Unreadable>,
    pub checks: Vec<String>,
}

/// Missing declared targets that break the element (rather than degrade it).
fn missing_is_error(kind: &str) -> bool {
    matches!(kind, "subform" | "shared_field" | "shared_column" | "custom_control" | "shared_action")
}

pub fn validate_design(s: &mut Session, a: AppValidateArgs) -> Result<AppValidateResult> {
    s.with_db(&a.database_path, Access::Read, |s, db| {
        let all = element::enumerate(db, &[])?;
        let index = Index::new(&all);
        let libs = library_names(&all);
        let elements = scope(db, &a.design_types)?;
        let mut out = AppValidateResult {
            checked: 0,
            valid: 0,
            invalid: 0,
            errors: 0,
            warnings: 0,
            elements: vec![],
            unreadable: vec![],
            checks: vec![
                "formula syntax (NSFFormulaCompile)".into(),
                "LotusScript compilation in memory (NSFNoteLSCompileExt; nothing saved)".into(),
                "LotusScript Use statements name existing libraries".into(),
                "XSP and custom-control configuration are well-formed XML".into(),
                "existing signatures verify".into(),
            ],
        };
        if a.check_references {
            out.checks.push("declared references resolve within this database (heuristic references are not checked)".into());
        }
        for e in &elements {
            let l = match load(s, db, e) {
                Ok(l) => l,
                Err(err) => {
                    out.unreadable.push(unreadable(e, err));
                    continue;
                }
            };
            let refs = if a.check_references { references_of(e, &l) } else { vec![] };
            let mut v = validate_loaded(db, e.clone(), &l.note, &l.units, &libs);
            // Missing declared targets, one problem per target with its first occurrence.
            let mut missing: Vec<(Reference, usize)> = Vec::new();
            for mut r in refs.into_iter().filter(|r| r.certainty == Certainty::Declared && r.kind != "uses_library") {
                index.resolve(&mut r);
                if r.resolved.is_none() && r.external_database.is_none() {
                    match missing.iter_mut().find(|(m, _)| m.kind == r.kind && m.target.eq_ignore_ascii_case(&r.target)) {
                        Some((_, n)) => *n += 1,
                        None => missing.push((r, 1)),
                    }
                }
            }
            for (r, n) in missing {
                let times = if n > 1 { format!(" ({n} references)") } else { String::new() };
                v.problems.push(Problem {
                    severity: if missing_is_error(&r.kind) { "error" } else { "warning" }.into(),
                    kind: "dependency".into(),
                    message: format!("{} '{}' does not exist in this database{times}", r.kind.replace('_', " "), r.target),
                    location: Some(r.location),
                    line: r.line,
                    column: None,
                });
            }
            if !a.include_warnings {
                v.problems.retain(|p| p.severity == "error");
            }
            let errors = v.problems.iter().filter(|p| p.severity == "error").count();
            out.checked += 1;
            out.errors += errors;
            out.warnings += v.problems.len() - errors;
            if errors == 0 {
                out.valid += 1;
            } else {
                out.invalid += 1;
            }
            if !v.problems.is_empty() {
                out.elements.push(ElementProblems { element: e.into(), valid: errors == 0, compilation: v.compilation, problems: v.problems });
            }
        }
        Ok(out)
    })
}

// ---------------------------------------------------------------------------------------------
// application_compile
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AppCompileArgs {
    pub database_path: String,
    /// Save regenerated LotusScript object code of elements that compile (required: false
    /// compiles in memory only).
    pub save: bool,
    /// Limit to these design types (default: every type that can hold LotusScript, formulas,
    /// XPages or Java).
    #[serde(default)]
    pub design_types: Vec<DesignType>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ElementCompile {
    pub element: Brief,
    pub status: CompileState,
    pub saved: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<Diagnostic>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unsupported: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct AppCompileResult {
    pub save: bool,
    pub checked: usize,
    pub compiled: usize,
    pub failed: usize,
    pub unsupported: usize,
    pub saved: usize,
    /// Elements with code (elements without any are only counted in `checked`).
    pub results: Vec<ElementCompile>,
    /// Elements that could not be processed.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<Unreadable>,
    /// Elements not attempted because the outcome of an earlier write is unknown.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub not_attempted: Vec<Brief>,
    pub warnings: Vec<String>,
}

const COMPILE_TYPES: &[DesignType] = &[
    DesignType::ScriptLibrary,
    DesignType::JavaLibrary,
    DesignType::ServerJavascriptLibrary,
    DesignType::DatabaseScript,
    DesignType::Form,
    DesignType::Subform,
    DesignType::Page,
    DesignType::Frameset,
    DesignType::View,
    DesignType::Folder,
    DesignType::Navigator,
    DesignType::SharedColumn,
    DesignType::SharedField,
    DesignType::SharedAction,
    DesignType::Outline,
    DesignType::Agent,
    DesignType::WebService,
    DesignType::Xpage,
    DesignType::CustomControl,
];

/// Orders LotusScript libraries so that each comes after the libraries it `Use`s (cycles
/// keep their relative order); other elements follow in their original order.
fn compile_order(s: &Session, db: &Database, elements: Vec<DesignEntry>) -> Vec<DesignEntry> {
    let (libs, rest): (Vec<_>, Vec<_>) = elements.into_iter().partition(|e| e.design_type == DesignType::ScriptLibrary);
    let mut uses: Vec<Vec<usize>> = Vec::with_capacity(libs.len());
    for l in &libs {
        let text = open_full(db, l).ok().and_then(|n| units(s, db, &n, l).ok()).map(|(u, _)| u.iter().filter_map(|u| (u.language == "lotusscript").then(|| text_of(u)).flatten().map(str::to_string)).collect::<Vec<_>>().join("\n")).unwrap_or_default();
        let deps = ls_uses(&text)
            .into_iter()
            .filter_map(|name| libs.iter().position(|x| x.name.eq_ignore_ascii_case(&name) || x.aliases.iter().any(|a| a.eq_ignore_ascii_case(&name))))
            .collect();
        uses.push(deps);
    }
    let mut order = Vec::with_capacity(libs.len());
    let mut state = vec![0u8; libs.len()]; // 0 new, 1 visiting, 2 done
    fn visit(i: usize, uses: &[Vec<usize>], state: &mut [u8], order: &mut Vec<usize>) {
        if state[i] != 0 {
            return;
        }
        state[i] = 1;
        for &d in &uses[i] {
            visit(d, uses, state, order);
        }
        state[i] = 2;
        order.push(i);
    }
    for i in 0..libs.len() {
        visit(i, &uses, &mut state, &mut order);
    }
    let mut libs: Vec<Option<DesignEntry>> = libs.into_iter().map(Some).collect();
    order.into_iter().filter_map(|i| libs[i].take()).chain(rest).collect()
}

pub fn compile(s: &mut Session, a: AppCompileArgs) -> Result<AppCompileResult> {
    let access = if a.save { Access::Write } else { Access::Read };
    s.with_db(&a.database_path, access, |s, db| {
        let types: &[DesignType] = if a.design_types.is_empty() { COMPILE_TYPES } else { &a.design_types };
        let elements = compile_order(s, db, element::enumerate(db, types)?);
        let mut out = AppCompileResult { save: a.save, checked: 0, compiled: 0, failed: 0, unsupported: 0, saved: 0, results: vec![], errors: vec![], not_attempted: vec![], warnings: vec![] };
        if !a.save {
            out.warnings.push("compiled in memory only; elements using script libraries were compiled against the libraries' stored object code".into());
        }
        let mut stop = false;
        for e in &elements {
            if stop {
                out.not_attempted.push(e.into());
                continue;
            }
            match compile_element(s, db, e, a.save) {
                Ok(r) => {
                    out.checked += 1;
                    match r.status {
                        CompileState::NotApplicable => continue,
                        CompileState::Compiled => out.compiled += 1,
                        CompileState::Failed => out.failed += 1,
                        _ => out.unsupported += 1,
                    }
                    if r.saved {
                        out.saved += 1;
                    }
                    let mut diagnostics = r.lotusscript.diagnostics;
                    if r.lotusscript.status == CompileState::Failed && diagnostics.is_empty() {
                        diagnostics.push(Diagnostic { line: None, module_line: None, column: None, message: r.lotusscript.native_message.unwrap_or_else(|| "LotusScript compilation failed".into()), location: None });
                    }
                    diagnostics.extend(r.formulas.errors);
                    out.results.push(ElementCompile { element: e.into(), status: r.status, saved: r.saved, diagnostics, unsupported: r.unsupported, warnings: r.warnings });
                }
                Err(err) => {
                    // Never continue writing after a write whose outcome is unknown.
                    stop = a.save && matches!(err.code, ErrorCode::OutcomeUnknown | ErrorCode::ServerUnavailable);
                    out.errors.push(unreadable(e, err));
                }
            }
        }
        if stop {
            out.warnings.push("stopped after a save whose outcome is unknown; check that element before compiling again".into());
        }
        Ok(out)
    })
}

// ---------------------------------------------------------------------------------------------
// application_get_field_usage
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FieldUsageArgs {
    pub database_path: String,
    /// Field (item) name; matched case-insensitively like Domino item names.
    pub field: String,
    /// Limit to these design types (default: all except xsp_properties).
    #[serde(default)]
    pub design_types: Vec<DesignType>,
    /// Include uses that may refer to something else (LotusScript extended syntax,
    /// identifiers shadowed by a formula variable). Default true.
    #[serde(default = "yes")]
    pub include_heuristic: bool,
    /// Maximum code uses to return (default 500, at most 5000).
    pub max_results: Option<usize>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct FieldDefinition {
    pub element: Brief,
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub field_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    pub allow_multi_values: bool,
    /// Inserted from a shared field.
    pub shared: bool,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ColumnUse {
    pub element: Brief,
    pub column: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct FieldUse {
    pub element: Brief,
    pub unit: String,
    pub language: String,
    pub line: u32,
    pub column: u32,
    /// read, write, default or binding.
    pub access: String,
    pub certainty: Certainty,
    pub text: String,
}

#[derive(Debug, Default, Serialize, schemars::JsonSchema)]
pub struct FieldUsageSummary {
    pub definitions: usize,
    pub view_columns: usize,
    pub uses: usize,
    pub reads: usize,
    pub writes: usize,
    pub bindings: usize,
    pub heuristic: usize,
    /// Distinct elements defining, showing or using the field.
    pub elements: usize,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct FieldUsageResult {
    pub field: String,
    /// Forms, subforms and pages that define the field, and shared fields of that name.
    pub definitions: Vec<FieldDefinition>,
    /// View and folder columns that show the field directly.
    pub view_columns: Vec<ColumnUse>,
    /// References in formulas, LotusScript, Java, JavaScript and XSP.
    pub uses: Vec<FieldUse>,
    pub summary: FieldUsageSummary,
    pub truncated: bool,
    pub scanned_elements: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unreadable: Vec<Unreadable>,
    pub limitations: Vec<String>,
}

pub fn field_usage(s: &mut Session, a: FieldUsageArgs) -> Result<FieldUsageResult> {
    let field = a.field.trim().to_string();
    if field.is_empty() {
        return Err(DominoError::invalid("field must not be empty"));
    }
    let max = a.max_results.unwrap_or(500).clamp(1, 5000);
    s.with_db(&a.database_path, Access::Read, |s, db| {
        let elements = scope(db, &a.design_types)?;
        let mut out = FieldUsageResult {
            field: field.clone(),
            definitions: vec![],
            view_columns: vec![],
            uses: vec![],
            summary: FieldUsageSummary::default(),
            truncated: false,
            scanned_elements: elements.len(),
            unreadable: vec![],
            limitations: vec![
                "uses are found syntactically; item names computed at run time are not found".into(),
                "documents are not scanned: items stored on documents without a field definition are not listed".into(),
                "formula identifiers are field references unless a temporary variable of the same name is assigned first (then reported as heuristic)".into(),
            ],
        };
        let mut touched = HashSet::new();
        let scanner = fields::Scanner::new(&field);
        for e in &elements {
            let l = match load(s, db, e) {
                Ok(l) => l,
                Err(err) => {
                    out.unreadable.push(unreadable(e, err));
                    continue;
                }
            };
            let parsed = (|| -> Result<()> {
                match (e.design_type, &l.dxl) {
                    (DesignType::Form | DesignType::Subform | DesignType::Page | DesignType::SharedField, Some(d)) => {
                        for f in structure::form(d)?.fields.into_iter().filter(|f| f.name.eq_ignore_ascii_case(&field)) {
                            out.definitions.push(FieldDefinition { element: e.into(), field_type: f.field_type, kind: f.kind, allow_multi_values: f.allow_multi_values, shared: f.shared });
                            touched.insert(e.unid.clone());
                        }
                    }
                    (DesignType::View | DesignType::Folder, Some(d)) => {
                        for c in structure::view(d)?.columns.into_iter().filter(|c| c.field.as_deref().is_some_and(|f| f.eq_ignore_ascii_case(&field))) {
                            out.view_columns.push(ColumnUse { element: e.into(), column: c.index, title: c.title });
                            touched.insert(e.unid.clone());
                        }
                    }
                    _ => {}
                }
                Ok(())
            })();
            if let Err(err) = parsed {
                out.unreadable.push(unreadable(e, err));
            }
            for u in &l.units {
                let Some(text) = text_of(u) else { continue };
                let Some(hits) = scanner.scan(&u.language, text) else { continue };
                if hits.is_empty() {
                    continue;
                }
                let lines: Vec<&str> = text.split('\n').collect();
                for h in hits.into_iter().filter(|h| a.include_heuristic || h.certain) {
                    touched.insert(e.unid.clone());
                    let sm = &mut out.summary;
                    match h.access {
                        "write" => sm.writes += 1,
                        "binding" => sm.bindings += 1,
                        _ => sm.reads += 1,
                    }
                    if !h.certain {
                        sm.heuristic += 1;
                    }
                    sm.uses += 1;
                    if out.uses.len() >= max {
                        out.truncated = true;
                        continue;
                    }
                    out.uses.push(FieldUse {
                        element: e.into(),
                        unit: u.id.clone(),
                        language: u.language.clone(),
                        line: h.line,
                        column: h.column,
                        access: h.access.into(),
                        certainty: if h.certain { Certainty::Declared } else { Certainty::Heuristic },
                        text: clip(lines.get(h.line as usize - 1).copied().unwrap_or("").trim(), 0, 0),
                    });
                }
            }
        }
        out.summary.definitions = out.definitions.len();
        out.summary.view_columns = out.view_columns.len();
        out.summary.elements = touched.len();
        Ok(out)
    })
}
