use domino_core::ops::analysis as ops;

use crate::registry::{Effect, Registry};

const SELECTOR: &str = "Identify the element with unid, note_id, or name (+ design_type; names and aliases match case-insensitively, ambiguous names fail with AMBIGUOUS_DESIGN_NAME).";

pub fn register(r: &mut Registry) {
    r.add(
        "design_search",
        Effect::ReadOnly,
        "Searches the source of design elements (every unit design_get_source exposes: LotusScript, formulas, \
         JavaScript, server JavaScript, XSP, CSS, XML) and optionally names, aliases and comments. Plain text by \
         default; regex=true for a regular expression (linear-time engine). Filter with design_types and languages. \
         Returns element, unit, line, column and the matching line for each hit (max_results, default 200).",
        ops::search,
    );
    r.add(
        "design_get_dependencies",
        Effect::ReadOnly,
        &format!(
            "Lists what a design element refers to: declared references (subforms, shared fields, shared actions, \
             embedded views/outlines, image resources, LotusScript Use libraries, XPages custom controls, script and \
             style sheet resources, dominoView/dominoDocument names, theme inheritance) and, unless \
             include_heuristic=false, names found as string literals in code (@DbLookup/@DbColumn views, \
             @Command([Compose]/[OpenView]/...), GetView/GetAgent, Form = \"...\" in selection formulas). Each \
             reference is resolved against this database's design; missing_declared lists declared targets that do \
             not exist. {SELECTOR}"
        ),
        ops::dependencies,
    );
    r.add(
        "design_get_references",
        Effect::ReadOnly,
        &format!(
            "Finds the design elements that refer to the given element (the reverse of design_get_dependencies), \
             scanning every element or only search_types. Each hit gives the referring element, reference kind, \
             location and whether it is declared or heuristic. {SELECTOR}"
        ),
        ops::referenced_by,
    );
}
