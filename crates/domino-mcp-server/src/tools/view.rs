use domino_core::ops::view as ops;

use crate::registry::{Effect, Feature, Registry};

pub fn register(r: &mut Registry) {
    r.add(
        "view_list",
        Effect::ReadOnly,
        "Lists views and folders: name, aliases, NoteID, UNID, kind (view, folder, navigator, shared_column), \
         private flag and modified time.",
        ops::list,
    );
    r.add(
        "view_get_info",
        Effect::ReadOnly,
        "Describes a view or folder: columns (title, programmatic name, formula, sorting, categorization, hidden), \
         selection formula and document count.",
        ops::info,
    );
    r.add(
        "view_get_entries",
        Effect::ReadOnly,
        "Reads view entries in view order with offset/limit paging: position, NoteID, UNID, indent, child counts \
         and column values keyed by column title (or programmatic name when titles are empty or duplicated). \
         Category rows are skipped unless include_categories=true.",
        ops::entries,
    );
    r.add(
        "view_find_by_key",
        Effect::ReadOnly,
        "Finds entries whose first sorted column(s) match the given keys (NIFFindByKey); partial=true matches text \
         prefixes. Returns the total match count and the entries (category rows omitted).",
        ops::find_by_key,
    );
    r.add(
        "view_refresh",
        Effect::ReadOnly,
        "Brings a view's index up to date (NIFUpdateCollection). Does not change documents or design.",
        ops::refresh,
    );
    r.add(
        "folder_add_documents",
        Effect::Write,
        "Adds documents (note_ids and/or unids) to a folder.",
        ops::folder_add,
    )
    .feature(Feature::DocumentWrites)
    .idempotent();
    r.add(
        "folder_remove_documents",
        Effect::Write,
        "Removes documents from a folder (the documents themselves are not deleted).",
        ops::folder_remove,
    )
    .feature(Feature::DocumentWrites)
    .idempotent();
}
