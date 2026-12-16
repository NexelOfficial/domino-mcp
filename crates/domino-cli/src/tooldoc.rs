//! Markdown reference of the registered tools (`domino-mcp tools --markdown`, and
//! docs/mcp-tools.md through `domino-mcp docs`).

use std::fmt::Write;

use domino_mcp_server::registry::{Effect, Registry, ToolDef};
use serde_json::{Map, Value};

const GROUPS: &[(&str, &str)] = &[
    ("runtime", "Runtime"),
    ("database", "Databases"),
    ("acl", "Access control"),
    ("document", "Documents"),
    ("folder", "Folders"),
    ("view", "Views: entries and structure"),
    ("search", "Search"),
    ("dql", "DQL"),
    ("design", "Design elements"),
    ("form", "Form structure"),
    ("application", "Applications and source control"),
    ("project", "Projects and sync"),
    ("agent", "Agents"),
];

fn effect(t: &ToolDef) -> &'static str {
    match t.effect {
        Effect::ReadOnly => "read-only",
        Effect::Write => "write",
        Effect::Destructive => "destructive",
    }
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").replace('|', "\\|")
}

/// All string values a schema allows, when it is an enumeration.
fn enum_values(v: &Value) -> Option<Vec<String>> {
    if let Some(e) = v.get("enum").and_then(Value::as_array) {
        return Some(e.iter().filter_map(|x| x.as_str().map(str::to_string)).collect());
    }
    if let Some(c) = v.get("const").and_then(Value::as_str) {
        return Some(vec![c.to_string()]);
    }
    let alts = v.get("oneOf").or_else(|| v.get("anyOf"))?.as_array()?;
    let mut out = Vec::new();
    for a in alts {
        if a.get("type").and_then(Value::as_str) == Some("null") {
            continue;
        }
        out.extend(enum_values(a)?);
    }
    Some(out)
}

fn type_of(v: &Value) -> String {
    if let Some(vals) = enum_values(v) {
        if vals.iter().any(|x| x == "form") && vals.iter().any(|x| x == "xpage") {
            return "design type".into();
        }
        if !vals.is_empty() {
            return vals.iter().map(|x| format!("`{x}`")).collect::<Vec<_>>().join(", ");
        }
    }
    if let Some(alts) = v.get("anyOf").or_else(|| v.get("oneOf")).and_then(Value::as_array) {
        let parts: Vec<String> = alts.iter().filter(|a| a.get("type").and_then(Value::as_str) != Some("null")).map(type_of).collect();
        return parts.join(" or ");
    }
    let ty = match v.get("type") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).filter(|s| *s != "null").collect::<Vec<_>>().join(" or "),
        _ => if v.get("properties").is_some() { "object".into() } else { "any".into() },
    };
    match ty.as_str() {
        "array" => match v.get("items") {
            Some(items) => format!("array of {}", type_of(items)),
            None => "array".into(),
        },
        "integer" | "number" => {
            let min = v.get("minimum").and_then(Value::as_f64);
            match min {
                Some(m) if m == 0.0 => format!("{ty} ≥ 0"),
                _ => ty,
            }
        }
        _ => ty,
    }
}

/// The object schema inside a property, if any (directly, as array items or in anyOf).
fn object_of(v: &Value) -> Option<&Map<String, Value>> {
    if v.get("properties").is_some() {
        return v.as_object();
    }
    if let Some(items) = v.get("items") {
        return object_of(items);
    }
    v.get("anyOf").and_then(Value::as_array).and_then(|alts| alts.iter().find_map(object_of))
}

pub fn rows(out: &mut String, schema: &Map<String, Value>, prefix: &str, depth: usize) {
    let required: Vec<&str> = schema.get("required").and_then(Value::as_array).map(|r| r.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    let Some(props) = schema.get("properties").and_then(Value::as_object) else { return };
    for (name, p) in props {
        let mut desc = p.get("description").and_then(Value::as_str).map(one_line).unwrap_or_default();
        if let Some(d) = p.get("default") {
            let empty = d.is_null() || d.is_object() || d.as_array().is_some_and(|a| a.is_empty());
            if !empty && !desc.to_lowercase().contains("default") {
                let _ = write!(desc, "{}Default: `{d}`.", if desc.is_empty() { "" } else { " " });
            }
        }
        let req = if required.contains(&name.as_str()) { "yes" } else { "" };
        let _ = writeln!(out, "| `{prefix}{name}` | {} | {req} | {desc} |", type_of(p));
        if depth < 2 {
            if let Some(obj) = object_of(p) {
                let sep = if p.get("items").is_some() { "[]." } else { "." };
                rows(out, obj, &format!("{prefix}{name}{sep}"), depth + 1);
            }
        }
    }
}

pub fn markdown(registry: &Registry) -> String {
    let tools = registry.tools();
    let mut out = String::new();
    let _ = writeln!(out, "# MCP tools\n");
    let _ = writeln!(
        out,
        "Generated from the tool registry by `domino-mcp docs` (scripts/gen-docs.ps1); regenerate it after changing a tool. \
         {} tools. Every database-scoped tool takes `database_path` (a local path relative to the Notes data \
         directory, an absolute path, or `server!!path`). Responses use the envelope described in \
         [architecture.md](architecture.md#responses).\n",
        tools.len()
    );
    let _ = writeln!(
        out,
        "**Effect** is the MCP annotation: read-only tools change nothing; write tools change the database (or, for \
         exports, local files); destructive tools delete or run code. **Features** name the `[features]` switches \
         in the configuration that must be on for the tool to run (see [installation.md](installation.md)).\n"
    );
    let _ = writeln!(out, "## Index\n\n| Tool | Effect | Features |\n|---|---|---|");
    for t in tools {
        let feats = t.features.iter().map(|f| format!("`{}`", f.key())).collect::<Vec<_>>().join(", ");
        let _ = writeln!(out, "| [`{0}`](#{0}) | {1} | {feats} |", t.name, effect(t));
    }
    let mut seen = std::collections::HashSet::new();
    let mut groups: Vec<(&str, String)> = GROUPS.iter().map(|(p, title)| (*p, title.to_string())).collect();
    for t in tools {
        let p = t.name.split('_').next().unwrap_or("");
        if !groups.iter().any(|(g, _)| *g == p) {
            groups.push((p, p.to_string()));
        }
    }
    for (prefix, title) in groups {
        let members: Vec<&ToolDef> = tools.iter().filter(|t| t.name.split('_').next() == Some(prefix)).collect();
        if members.is_empty() {
            continue;
        }
        let _ = writeln!(out, "\n## {title}\n");
        for t in members {
            if !seen.insert(t.name) {
                continue;
            }
            let _ = writeln!(out, "### {}\n", t.name);
            let mut facts = vec![format!("**Effect:** {}", effect(t))];
            if t.idempotent {
                facts.push("idempotent".into());
            }
            if !t.features.is_empty() {
                facts.push(format!("**Features:** {}", t.features.iter().map(|f| format!("`{}`", f.key())).collect::<Vec<_>>().join(", ")));
            }
            let _ = writeln!(out, "{}\n", facts.join(" · "));
            let _ = writeln!(out, "{}\n", t.description.split_whitespace().collect::<Vec<_>>().join(" "));
            let schema = &*t.input_schema;
            if schema.get("properties").and_then(Value::as_object).is_some_and(|p| !p.is_empty()) {
                let _ = writeln!(out, "| Parameter | Type | Required | Description |\n|---|---|---|---|");
                rows(&mut out, schema, "", 0);
                out.push('\n');
            } else {
                let _ = writeln!(out, "No parameters.\n");
            }
        }
    }
    out
}
