use domino_core::ops::structure as ops;

use crate::registry::{Effect, Feature, Registry};

const FORM: &str = "Identify the form by name or alias in `form` (design_type subform or page for those), or by unid/note_id.";
const VIEW: &str = "Identify the view by name or alias in `view` (design_type folder for folders), or by unid/note_id.";
const WRITE: &str = "Only the addressed DXL element changes; the element is re-imported with the native DXL importer \
    (UNID kept, items DXL cannot carry preserved, LotusScript compiled with rollback on errors) and re-read to verify. \
    Supports expected_revision, dry_run (returns the DXL diff without saving) and snapshots.";

pub fn register(r: &mut Registry) {
    r.add(
        "form_list_fields",
        Effect::ReadOnly,
        &format!("Lists the fields and shared-field references of a form, subform or page in document order (type, kind, multi-value, which formulas/events exist) plus inserted subforms. {FORM}"),
        ops::list_fields,
    );
    r.add(
        "form_get_field",
        Effect::ReadOnly,
        &format!(
            "Returns one field with its DXL properties: type, kind (editable/computed/computedwhencomposed/computedfordisplay), \
             multi-value, description, default_value or computed_formula (both are the DXL defaultvalue event), \
             input_translation, input_validation, html_attributes, other events, keyword choices, remaining attributes, \
             and the field's DXL. {FORM}"
        ),
        ops::get_field,
    );
    r.add(
        "form_get_events",
        Effect::ReadOnly,
        &format!("Returns the element-level code of a form/subform/page: LotusScript (Options)/(Declarations), queryopen, postopen, querysave, ..., and formula events (windowtitle, webqueryopen, ...), each with the unit id design_update_source accepts. {FORM}"),
        ops::get_events,
    );
    r.add(
        "form_add_field",
        Effect::Write,
        &format!(
            "Adds a field in a new paragraph (after_field, before_field, or at the end of the body; optional label text). \
             field: name, type (text, number, datetime, richtext, keyword, names, authors, readers, password, formula, \
             timezone, richtextlite, color), kind, allow_multi_values, description, default_value or computed_formula, \
             input_translation, input_validation, html_attributes, keyword_choices, attributes (other DXL <field> \
             attributes). Formulas are checked with NSFFormulaCompile first. Notes has no 'required' flag: use \
             input_validation. {WRITE} {FORM}"
        ),
        ops::add_field,
    )
    .feature(Feature::DesignWrites);
    r.add(
        "form_update_field",
        Effect::Write,
        &format!(
            "Changes properties of one field; properties not given are kept (an empty formula string removes that formula; \
             attributes with null remove a DXL attribute). Renaming does not rename document items or references \
             elsewhere. Shared fields are edited in their shared_field element. {WRITE} {FORM}"
        ),
        ops::update_field,
    )
    .feature(Feature::DesignWrites);
    r.add(
        "form_remove_field",
        Effect::Destructive,
        &format!("Removes one field (or shared-field reference) from a form; remove_paragraph=true also removes its paragraph and label. Document items are not touched. {WRITE} {FORM}"),
        ops::remove_field,
    )
    .feature(Feature::DesignWrites);
    r.add(
        "form_add_subform",
        Effect::Write,
        &format!("Inserts an existing subform in a new paragraph (after_field/before_field or at the end of the body). {WRITE} {FORM}"),
        ops::add_subform,
    )
    .feature(Feature::DesignWrites);
    r.add(
        "form_remove_subform",
        Effect::Write,
        &format!("Removes an inserted (non-computed) subform from a form. {WRITE} {FORM}"),
        ops::remove_subform,
    )
    .feature(Feature::DesignWrites);
    r.add(
        "form_update_event",
        Effect::Write,
        &format!(
            "Sets, replaces or (with empty code) removes element-level code: LotusScript events (queryopen, postopen, \
             querysave, postsave, queryclose, querymodechange, postmodechange, queryrecalc, postrecalc, initialize, \
             terminate, onload, onunload, onsubmit) with the complete Sub, the options/declarations sections, and \
             formula events (windowtitle, webqueryopen, webquerysave, htmlhead, htmlbody, targetframe, helprequest, \
             alternatehtml, htmlattributes). LotusScript is compiled after the import and the previous version is \
             restored on errors. {WRITE} {FORM}"
        ),
        ops::update_event,
    )
    .feature(Feature::DesignWrites);
    r.add(
        "view_get_columns",
        Effect::ReadOnly,
        &format!("Returns a view's selection formula, columns (title, programmatic name, formula or field, sort, categorized, hidden, responses-only, width, other attributes, events) and view events. {VIEW}"),
        ops::get_columns,
    );
    r.add(
        "view_add_column",
        Effect::Write,
        &format!(
            "Adds a column at position (1-based, default last). column: title, field (show an item) or formula, item_name, \
             sort (ascending/descending/none), categorized, hidden, responses_only, width, attributes (other DXL \
             <column> attributes). Formulas are checked with NSFFormulaCompile. The view index is rebuilt by Domino. \
             {WRITE} {VIEW}"
        ),
        ops::add_column,
    )
    .feature(Feature::DesignWrites);
    r.add(
        "view_update_column",
        Effect::Write,
        &format!("Changes properties of one column (column: number, title or programmatic name); properties not given are kept. {WRITE} {VIEW}"),
        ops::update_column,
    )
    .feature(Feature::DesignWrites);
    r.add(
        "view_remove_column",
        Effect::Destructive,
        &format!("Removes one column (number, title or programmatic name). {WRITE} {VIEW}"),
        ops::remove_column,
    )
    .feature(Feature::DesignWrites);
    r.add(
        "view_reorder_columns",
        Effect::Write,
        &format!("Reorders the columns: order lists every column exactly once (current numbers, titles or programmatic names). Column-number references elsewhere are not adjusted. {WRITE} {VIEW}"),
        ops::reorder_columns,
    )
    .feature(Feature::DesignWrites);
    r.add(
        "view_update_selection_formula",
        Effect::Write,
        &format!("Replaces the view selection formula (e.g. SELECT Form = \"Customer\"), checked with NSFFormulaCompile before saving. {WRITE} {VIEW}"),
        ops::update_selection,
    )
    .feature(Feature::DesignWrites);
}
