use domino_core::ops::application as ops;

use crate::registry::{Effect, Feature, Registry};

pub fn register(r: &mut Registry) {
    r.add(
        "application_get_design_summary",
        Effect::ReadOnly,
        "Quick overview of a database's design without opening any element: title, template names, replica ID, \
         design modification time, element counts and names per design type, code languages, inherited templates \
         ($Class) and counts of elements that prohibit design refresh or are hidden from Notes or the web. Use \
         application_analyze for fields, columns, agents, dependencies and compilation problems.",
        ops::design_summary,
    );
    r.add(
        "application_analyze",
        Effect::ReadOnly,
        "Full inventory of an application: forms, subforms and pages with their fields, subforms and events; views and \
         folders with selection formulas and columns; agents with trigger, schedule and target; script libraries with \
         Use statements and subs/functions/classes; XPages and custom controls with their declared references; file, \
         image, style sheet and theme resources (MIME type, size); a dependency overview (resolved, external and \
         missing references, most referenced elements); and, unless check_compilation=false, compilation problems \
         from formula syntax checks and in-memory LotusScript compilation (nothing is saved). References are found \
         syntactically: names computed at run time are not resolved, and heuristic references are marked as such. \
         Reads every element, so it takes a few seconds on large designs; narrow with design_types.",
        ops::analyze,
    );
    r.add(
        "application_get_dependency_graph",
        Effect::ReadOnly,
        "Dependency graph of the design: nodes are design elements (plus missing targets and other databases unless \
         include_unresolved=false) and edges are references with kind, certainty (declared or heuristic) and count. \
         format=mermaid or dot adds a text rendering (heuristic edges dashed). Elements without any reference are \
         counted in isolated_elements rather than listed. Same reference rules as design_get_dependencies.",
        ops::dependency_graph,
    );
    r.add(
        "application_search_source",
        Effect::ReadOnly,
        "Searches all design source of the application (LotusScript, formulas, JavaScript, server JavaScript, XSP, \
         CSS, XML, Java source) for `search`: literal and case-insensitive by default, regex=true for a regular \
         expression (linear-time engine), case_sensitive=true to match case. Filter with design_types and languages. \
         Each match has element, unit, 1-based line and column and the line text; include_context=true adds \
         context_lines (default 2) before and after. max_results defaults to 200 (at most 2000); truncated reports \
         more matches.",
        ops::search_source,
    );
    r.add(
        "application_validate_design",
        Effect::ReadOnly,
        "Validates every design element without saving anything: formula syntax, LotusScript compiled in memory, \
         LotusScript Use libraries present, XSP and custom-control configuration well-formed, signatures that \
         verify, and (unless check_references=false) declared references such as subforms, shared fields and \
         columns, custom controls and resources that exist in this database. Returns counts plus only the elements \
         with problems. XPages and Java cannot be compiled through the C API and are reported as warnings.",
        ops::validate_design,
    );
    r.add(
        "application_compile",
        Effect::Write,
        "Compiles the application's code with the native compilers: LotusScript via NSFNoteLSCompileExt (script \
         libraries first, in Use order) and every formula via NSFFormulaCompile. `save` is required: true saves the \
         regenerated LotusScript object code of each element that compiles (changing its revision and invalidating \
         its signature); false compiles in memory only. Elements that fail are never saved. XPages and Java report \
         unsupported. Stops before the next element if a save's outcome is unknown. Agents are never run.",
        ops::compile,
    )
    .feature(Feature::DesignWrites);
    r.add(
        "application_get_field_usage",
        Effect::ReadOnly,
        "Finds where a field (item) is defined and used across the design: field definitions on forms, subforms and \
         pages and shared fields of that name; view and folder columns that show it directly; and uses in formulas \
         (identifiers, FIELD/DEFAULT assignments, @GetField/@SetField/@GetDocField/@SetDocField), LotusScript \
         (GetItemValue, ReplaceItemValue, FieldGetText, ... and extended syntax doc.Field), Java and server \
         JavaScript (getItemValue..., replaceItemValue, getValue/setValue) and XSP value bindings. Each use has \
         element, unit, line, column, access (read, write, default, binding) and certainty (declared, or heuristic \
         when the syntax may mean something else). Documents are not scanned.",
        ops::field_usage,
    );
}
