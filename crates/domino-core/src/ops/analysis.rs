//! Cross-element design analysis: source search, dependencies and reverse references.

use serde::{Deserialize, Serialize};

use crate::database::Database;
use crate::design::deps::{self, Certainty, Index, Reference};
use crate::design::element::{self, DesignEntry};
use crate::design::source::Unit;
use crate::design::DesignType;
use crate::error::{DominoError, ErrorCode, Result};
use crate::{Access, Session};

use super::design::{open_full, selector};
use super::source::{text_of, units};

/// Short identification of a design element in analysis results.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Brief {
    pub name: String,
    pub design_type: DesignType,
    pub unid: String,
    pub note_id: String,
}

impl From<&DesignEntry> for Brief {
    fn from(e: &DesignEntry) -> Self {
        Brief { name: e.name.clone(), design_type: e.design_type, unid: e.unid.clone(), note_id: e.note_id.clone() }
    }
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Unreadable {
    pub element: Brief,
    pub code: ErrorCode,
    pub message: String,
}

fn yes() -> bool {
    true
}

/// Elements in scope: the requested types, or everything except Designer-generated XPages
/// property bundles.
pub(crate) fn scope(db: &Database, types: &[DesignType]) -> Result<Vec<DesignEntry>> {
    let mut v = element::enumerate(db, types)?;
    if types.is_empty() {
        v.retain(|e| e.design_type != DesignType::XspProperties);
    }
    Ok(v)
}

/// Source units and Designer DXL of one element.
fn read(s: &Session, db: &Database, e: &DesignEntry) -> Result<(Vec<Unit>, Option<String>)> {
    let note = open_full(db, e)?;
    units(s, db, &note, e)
}

fn references(s: &Session, db: &Database, e: &DesignEntry) -> Result<Vec<Reference>> {
    let (units, dxl) = read(s, db, e)?;
    let mut refs = deps::from_units(&units, e.design_type);
    if let Some(d) = dxl {
        refs.extend(deps::from_dxl(&d));
    }
    Ok(refs)
}

// ---------------------------------------------------------------------------------------------
// design_search
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SearchArgs {
    pub database_path: String,
    /// Text to find (a regular expression when `regex` is true).
    pub query: String,
    #[serde(default)]
    pub regex: bool,
    #[serde(default)]
    pub case_sensitive: bool,
    /// Limit to these design types (default: all except xsp_properties).
    #[serde(default)]
    pub design_types: Vec<DesignType>,
    /// Limit to source units in these languages (lotusscript, formula, javascript,
    /// server_javascript, xsp, css, xml, ...).
    #[serde(default)]
    pub languages: Vec<String>,
    /// Also match element names, aliases and comments. Default true.
    #[serde(default = "yes")]
    pub search_names: bool,
    /// Maximum source matches to return (default 200, at most 2000).
    pub max_results: Option<usize>,
    /// Lines of surrounding context to return with each match (0-10, default 0).
    #[serde(default)]
    pub context_lines: usize,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct SourceMatch {
    pub element: Brief,
    pub unit: String,
    pub language: String,
    pub line: u32,
    pub column: u32,
    /// The matching line (shortened around the match when long).
    pub text: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub before: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<String>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct NameMatch {
    pub element: Brief,
    /// name, alias or comment.
    pub field: String,
    pub value: String,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct SearchResult {
    pub query: String,
    pub scanned_elements: usize,
    pub matched_elements: usize,
    pub matches: Vec<SourceMatch>,
    pub name_matches: Vec<NameMatch>,
    /// More matches exist than were returned.
    pub truncated: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unreadable: Vec<Unreadable>,
}

fn matcher(query: &str, regex: bool, case_sensitive: bool) -> Result<regex::Regex> {
    if query.is_empty() {
        return Err(DominoError::invalid("query must not be empty"));
    }
    let pattern = if regex { query.to_string() } else { regex::escape(query) };
    regex::RegexBuilder::new(&pattern)
        .case_insensitive(!case_sensitive)
        .multi_line(true)
        .size_limit(1 << 20)
        .build()
        .map_err(|e| DominoError::invalid(format!("invalid regular expression: {e}")))
}

/// Shortens a long line to about 240 characters around byte range `start..end`.
pub(crate) fn clip(line: &str, start: usize, end: usize) -> String {
    const MAX: usize = 240;
    let line = line.trim_end_matches('\r');
    if line.chars().count() <= MAX {
        return line.to_string();
    }
    let floor = |mut i: usize| {
        while i > 0 && !line.is_char_boundary(i) {
            i -= 1;
        }
        i
    };
    let from = floor(start.saturating_sub(100));
    let to = floor((end + 100).min(line.len()));
    let to = if to < end.min(line.len()) { line.len() } else { to };
    format!("{}{}{}", if from > 0 { "…" } else { "" }, &line[from..to], if to < line.len() { "…" } else { "" })
}

pub fn search(s: &mut Session, a: SearchArgs) -> Result<SearchResult> {
    let re = matcher(&a.query, a.regex, a.case_sensitive)?;
    let max = a.max_results.unwrap_or(200).clamp(1, 2000);
    let ctx = a.context_lines.min(10);
    s.with_db(&a.database_path, Access::Read, |s, db| {
        let elements = scope(db, &a.design_types)?;
        let mut matches = Vec::new();
        let mut name_matches = Vec::new();
        let mut unreadable = Vec::new();
        let mut matched = std::collections::HashSet::new();
        let mut truncated = false;
        for e in &elements {
            if a.search_names {
                let fields = std::iter::once(("name", &e.name)).chain(e.aliases.iter().map(|x| ("alias", x))).chain(e.comment.iter().map(|c| ("comment", c)));
                for (field, value) in fields {
                    if re.is_match(value) {
                        name_matches.push(NameMatch { element: e.into(), field: field.into(), value: value.clone() });
                        matched.insert(e.unid.clone());
                    }
                }
            }
            let units = match read(s, db, e) {
                Ok((u, _)) => u,
                Err(err) => {
                    unreadable.push(Unreadable { element: e.into(), code: err.code, message: err.message });
                    continue;
                }
            };
            for u in units.iter().filter(|u| a.languages.is_empty() || a.languages.iter().any(|l| l.eq_ignore_ascii_case(&u.language))) {
                let Some(text) = text_of(u) else { continue };
                let all_lines: Vec<&str> = if ctx > 0 { text.split('\n').collect() } else { Vec::new() };
                let mut line_no = 1u32;
                let mut line_start = 0usize;
                let mut scanned_to = 0usize;
                for m in re.find_iter(text) {
                    // Advance the line counter to the match.
                    line_no += text[scanned_to..m.start()].matches('\n').count() as u32;
                    if let Some(p) = text[..m.start()].rfind('\n') {
                        line_start = p + 1;
                    }
                    scanned_to = m.start();
                    let line_end = text[m.start()..].find('\n').map(|p| m.start() + p).unwrap_or(text.len());
                    matched.insert(e.unid.clone());
                    if matches.len() >= max {
                        truncated = true;
                        break;
                    }
                    let col = text[line_start..m.start()].chars().count() as u32 + 1;
                    let line = &text[line_start..line_end];
                    let (before, after) = if ctx > 0 {
                        let i = line_no as usize - 1;
                        let short = |l: &&str| clip(l, 0, 0);
                        (all_lines[i.saturating_sub(ctx)..i].iter().map(short).collect(), all_lines[(i + 1).min(all_lines.len())..(i + 1 + ctx).min(all_lines.len())].iter().map(short).collect())
                    } else {
                        (Vec::new(), Vec::new())
                    };
                    matches.push(SourceMatch {
                        element: e.into(),
                        unit: u.id.clone(),
                        language: u.language.clone(),
                        line: line_no,
                        column: col,
                        text: clip(line, m.start() - line_start, (m.end().min(line_end)) - line_start),
                        before,
                        after,
                    });
                }
            }
        }
        Ok(SearchResult { query: a.query.clone(), scanned_elements: elements.len(), matched_elements: matched.len(), matches, name_matches, truncated, unreadable })
    })
}

// ---------------------------------------------------------------------------------------------
// design_get_dependencies
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DependenciesArgs {
    pub database_path: String,
    pub design_type: Option<DesignType>,
    pub name: Option<String>,
    pub unid: Option<String>,
    pub note_id: Option<String>,
    /// Include names found as string literals in code (default true).
    #[serde(default = "yes")]
    pub include_heuristic: bool,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct DependencySummary {
    pub total: usize,
    pub declared: usize,
    pub heuristic: usize,
    pub resolved: usize,
    pub external: usize,
    /// Declared references whose target does not exist in this database.
    pub missing_declared: Vec<String>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct DependenciesResult {
    pub element: DesignEntry,
    pub dependencies: Vec<Reference>,
    pub summary: DependencySummary,
    /// What the analysis cannot see.
    pub limitations: Vec<String>,
}

fn limitations() -> Vec<String> {
    vec![
        "names computed at run time (formulas, variables, @Subset(@DbName...) concatenations) are not resolved".into(),
        "heuristic references are string literals in code that look like design names; verify them before acting".into(),
        "references from documents (e.g. Form items) and from other databases are not included".into(),
    ]
}

fn summarize(refs: &[Reference]) -> DependencySummary {
    let mut missing: Vec<String> = refs
        .iter()
        .filter(|r| r.certainty == Certainty::Declared && r.resolved.is_none() && r.external_database.is_none())
        .map(|r| format!("{} '{}'", r.kind, r.target))
        .collect();
    missing.sort();
    missing.dedup();
    DependencySummary {
        total: refs.len(),
        declared: refs.iter().filter(|r| r.certainty == Certainty::Declared).count(),
        heuristic: refs.iter().filter(|r| r.certainty == Certainty::Heuristic).count(),
        resolved: refs.iter().filter(|r| r.resolved.is_some()).count(),
        external: refs.iter().filter(|r| r.external_database.is_some()).count(),
        missing_declared: missing,
    }
}

pub fn dependencies(s: &mut Session, a: DependenciesArgs) -> Result<DependenciesResult> {
    s.with_db(&a.database_path, Access::Read, |s, db| {
        let e = element::resolve(db, &selector(a.design_type, &a.name, &a.unid, &a.note_id))?;
        let all = element::enumerate(db, &[])?;
        let index = Index::new(&all);
        let mut refs = references(s, db, &e)?;
        if !a.include_heuristic {
            refs.retain(|r| r.certainty == Certainty::Declared);
        }
        for r in refs.iter_mut() {
            index.resolve(r);
        }
        let summary = summarize(&refs);
        Ok(DependenciesResult { element: e, dependencies: refs, summary, limitations: limitations() })
    })
}

// ---------------------------------------------------------------------------------------------
// design_get_references
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReferencesArgs {
    pub database_path: String,
    pub design_type: Option<DesignType>,
    pub name: Option<String>,
    pub unid: Option<String>,
    pub note_id: Option<String>,
    /// Only look for references in these design types (default: all).
    #[serde(default)]
    pub search_types: Vec<DesignType>,
    /// Include names found as string literals in code (default true).
    #[serde(default = "yes")]
    pub include_heuristic: bool,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ReferencedBy {
    pub element: Brief,
    pub kind: String,
    pub location: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    pub certainty: Certainty,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ReferencesResult {
    pub element: DesignEntry,
    pub referenced_by: Vec<ReferencedBy>,
    /// Distinct elements referring to this one.
    pub referencing_elements: usize,
    pub scanned_elements: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unreadable: Vec<Unreadable>,
    pub limitations: Vec<String>,
}

pub fn referenced_by(s: &mut Session, a: ReferencesArgs) -> Result<ReferencesResult> {
    s.with_db(&a.database_path, Access::Read, |s, db| {
        let target = element::resolve(db, &selector(a.design_type, &a.name, &a.unid, &a.note_id))?;
        let all = element::enumerate(db, &[])?;
        let index = Index::new(&all);
        let candidates = scope(db, &a.search_types)?;
        let mut found = Vec::new();
        let mut unreadable = Vec::new();
        for e in candidates.iter().filter(|e| e.unid != target.unid) {
            let refs = match references(s, db, e) {
                Ok(r) => r,
                Err(err) => {
                    unreadable.push(Unreadable { element: e.into(), code: err.code, message: err.message });
                    continue;
                }
            };
            for mut r in refs {
                if !a.include_heuristic && r.certainty == Certainty::Heuristic {
                    continue;
                }
                index.resolve(&mut r);
                if r.resolved.as_ref().is_some_and(|x| x.unid == target.unid) {
                    found.push(ReferencedBy { element: e.into(), kind: r.kind, location: r.location, line: r.line, certainty: r.certainty });
                }
            }
        }
        let referencing = found.iter().map(|f| &f.element.unid).collect::<std::collections::HashSet<_>>().len();
        Ok(ReferencesResult { element: target, referenced_by: found, referencing_elements: referencing, scanned_elements: candidates.len(), unreadable, limitations: limitations() })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipping() {
        assert_eq!(clip("short", 0, 2), "short");
        let long = format!("{}MATCH{}", "a".repeat(300), "b".repeat(300));
        let c = clip(&long, 300, 305);
        assert!(c.contains("MATCH") && c.starts_with('…') && c.ends_with('…'));
        assert!(matcher("", false, false).is_err());
        assert!(matcher("a.b", false, false).unwrap().is_match("A.B"));
        assert!(!matcher("a.b", false, false).unwrap().is_match("axb"));
        assert!(matcher("(", true, false).is_err());
    }
}
