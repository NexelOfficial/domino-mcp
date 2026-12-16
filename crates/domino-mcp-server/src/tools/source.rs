use domino_core::ops::source as ops;

use crate::registry::{Effect, Feature, Registry};

pub fn register(r: &mut Registry) {
    r.add(
        "design_get_source",
        Effect::ReadOnly,
        "Returns the editable source of a design element as units: LotusScript libraries, LotusScript and formula \
         agents, JavaScript / server JavaScript libraries, XPages and custom controls (.xsp and .xsp-config), style \
         sheets and file resources come from their native items; code embedded in forms, subforms, pages, views, \
         folders, shared actions and similar elements comes from Designer DXL (one unit per <code> element, e.g. \
         field[Subject]/code[defaultvalue], code[queryopen], column[2]/code[value], code[selection]). Each unit has an \
         id, language, storage, line ending, line count and SHA-256. Use include_text=false to list units, unit + \
         start_line/end_line for a numbered excerpt. Identify the element with unid, note_id, or name (+ design_type).",
        ops::get_source,
    );
    r.add(
        "design_update_source",
        Effect::Write,
        "Edits one source unit. operation: replace_all (content, or content_base64 for file content), replace_text \
         (old_text/new_text, fails unless found exactly expected_matches times, default 1), replacements (list, \
         applied in order), replace_lines (start_line..end_line replaced by new_text), patch (unified diff; hunks \
         with line numbers or bare '@@' hunks located by their exact, unique context). Line endings \
         and encoding of the stored source are preserved. LotusScript is compiled before saving with \
         NSFNoteLSCompileExt and nothing is saved on compile errors (diagnostics returned) unless \
         save_on_compile_error=true; formulas are compiled with NSFFormulaCompile; XSP must be well-formed XML. Code \
         inside forms/views is written through the native DXL importer and the previous version is restored if its \
         LotusScript does not compile. XPages: the source is saved but cannot be compiled through the C API \
         (compilation.status=unsupported, stale_artifacts lists the old generated classes). Supports \
         expected_revision, expected_sha256, dry_run (diff and in-memory compile without saving) and snapshots.",
        ops::update_source,
    )
    .feature(Feature::DesignWrites);
    r.add(
        "design_compile",
        Effect::Write,
        "Compiles a design element with the native compilers: LotusScript via NSFNoteLSCompileExt (diagnostics with \
         line numbers; the compiler reports the first error per module) and every formula via NSFFormulaCompile. \
         With save=true (default) the regenerated LotusScript object code is saved when compilation succeeds, which \
         changes the revision and invalidates an existing signature. XPages, Java and JavaScript report unsupported \
         or not_applicable. Agents are never run.",
        ops::compile_design,
    )
    .feature(Feature::DesignWrites);
    r.add(
        "design_validate",
        Effect::ReadOnly,
        "Validates a design element without saving: LotusScript compiled in memory, formula syntax, LotusScript \
         `Use` dependencies present in the database, XSP/xsp-config well-formedness, and signature validity. Returns \
         valid plus a list of problems with locations.",
        ops::validate,
    );
}
