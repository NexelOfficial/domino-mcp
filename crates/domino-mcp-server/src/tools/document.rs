use domino_core::ops::document as ops;

use crate::registry::{Effect, Feature, Registry};

pub fn register(r: &mut Registry) {
    r.add(
        "document_get",
        Effect::ReadOnly,
        "Reads one document by note_id (hex) or unid. Returns NoteID, UNID, revision, created/modified, form, \
         response parent, Readers/Authors, attachment metadata and items. format=simple (default) maps item names to \
         plain JSON values (rich text as plain text); format=typed returns every item with native type, flags, size \
         and a typed value (include_raw_rich_text adds the exact CD records). MIME bodies are converted to rich text \
         for reading unless raw_mime=true.",
        ops::get,
    );
    r.add(
        "document_get_many",
        Effect::ReadOnly,
        "Reads several documents by note_ids and/or unids (up to query.max_limit). Each result contains the \
         document or a per-document error (for example DOCUMENT_NOT_FOUND).",
        ops::get_many,
    );
    r.add(
        "document_list_items",
        Effect::ReadOnly,
        "Lists the items of a document: name, native type, flags (summary, names, readers, authors, protected, \
         sign, seal), and size; include_values adds decoded values.",
        ops::list_items,
    );
    r.add(
        "document_get_item",
        Effect::ReadOnly,
        "Reads every item with the given name from a document, with native type, flags, size and typed value. \
         Rich text returns plain text, and the exact CD records as base64 with include_raw_rich_text.",
        ops::get_item,
    );
    r.add(
        "document_create",
        Effect::Write,
        "Creates and saves a document. items maps item names to values: plain JSON infers text, number, text list or \
         number list; typed objects cover datetime, datetime_list, names, readers, authors, rich_text and \
         note_ref_list. parent_unid makes it a response document. compute_with_form runs the form's field formulas \
         first and does not save when validation fails. Native Domino security (ACL, Authors) applies.",
        ops::create,
    )
    .feature(Feature::DocumentWrites);
    r.add(
        "document_update",
        Effect::Write,
        "Updates and saves a document: writes items (existing flags such as Readers/Authors/Names are kept), removes \
         remove_items, optionally runs compute_with_form. expected_revision gives optimistic concurrency \
         (REVISION_CONFLICT when the document changed). Removing or downgrading Readers/Authors items needs \
         confirm_security_change. Design notes are refused: use the design tools.",
        ops::update,
    )
    .feature(Feature::DocumentWrites);
    r.add(
        "document_delete",
        Effect::Destructive,
        "Deletes a document (leaving a deletion stub for replication). Optional expected_revision. Design notes are \
         refused.",
        ops::delete,
    )
    .feature(Feature::DocumentWrites);
    r.add(
        "document_set_item",
        Effect::Write,
        "Writes one item (replacing all items of that name) and saves the document. flags replaces the item flags; \
         omitted, the existing flags are kept. On a design note (raw design write) only with [features].raw_design_writes \
         (off by default): the element is snapshotted first and nothing is validated, compiled or re-signed.",
        ops::set_item,
    )
    .feature(Feature::DocumentWrites);
    r.add(
        "document_remove_item",
        Effect::Write,
        "Removes every item with the given name and saves the document. Readers/Authors items need \
         confirm_security_change. $FILE, $Revisions, $UpdatedBy, $Signature and encryption items are refused. On a design \
         note only with [features].raw_design_writes (off by default), after a snapshot.",
        ops::remove_item,
    )
    .feature(Feature::DocumentWrites);
    r.add(
        "document_compute_with_form",
        Effect::Write,
        "Runs the document's form formulas (default value, input translation, input validation, computed fields) \
         with NSFNoteComputeWithForm and reports validation errors and changed items. Dry run by default; save=true \
         saves when validation succeeds. Form formulas run with the current identity and can have the side effects \
         any form formula can have.",
        ops::compute_with_form,
    )
    .feature(Feature::DocumentWrites);
    r.add(
        "document_list_attachments",
        Effect::ReadOnly,
        "Lists file attachments ($FILE objects) of a document: name, size, created/modified times, compression.",
        ops::list_attachments,
    );
    r.add(
        "document_read_attachment",
        Effect::ReadOnly,
        "Returns the content of one attachment as base64, up to max_content_bytes. Use document_extract_attachment \
         for large files.",
        ops::read_attachment,
    );
    r.add(
        "document_extract_attachment",
        Effect::Write,
        "Writes one attachment to an absolute local file path (subject to filesystem.allowed_dirs). Does not change \
         the document. Refuses to overwrite unless overwrite=true.",
        ops::extract_attachment,
    );
    r.add(
        "document_add_attachment",
        Effect::Write,
        "Attaches a local file (absolute path, subject to filesystem.allowed_dirs) to a document as a $FILE object \
         and saves. The file is attached to the document, not placed inside a rich text item. replace=true replaces \
         an attachment with the same name.",
        ops::add_attachment,
    )
    .feature(Feature::DocumentWrites);
    r.add(
        "document_remove_attachment",
        Effect::Write,
        "Removes one attachment from a document and saves. Rich text items may still contain an icon that referred \
         to the file.",
        ops::remove_attachment,
    )
    .feature(Feature::DocumentWrites);
}
