use domino_core::ops::design as ops;

use crate::registry::{Effect, Feature, Registry};

const SELECTOR: &str = "Identify the element with exactly one of: unid, note_id (database-specific), or name \
    (name or alias, case-insensitive; add design_type when names may collide). Ambiguous names fail with \
    AMBIGUOUS_DESIGN_NAME and list the candidates.";

pub fn register(r: &mut Registry) {
    r.add(
        "design_list",
        Effect::ReadOnly,
        "Lists design elements with name, aliases, design_type, NoteID, UNID, $Flags/$FlagsExt, modified time, \
         revision token, comment, language (code elements), inherited template ($Class) and hide/prohibit-refresh \
         flags. Filter with design_types (form, subform, page, frameset, view, folder, navigator, shared_column, \
         shared_field, outline, agent, script_library, javascript_library, server_javascript_library, java_library, \
         database_script, shared_action, xpage, custom_control, xsp_properties (omitted unless requested), file_resource, stylesheet, image_resource, theme, \
         java_resource, web_service, about_document, using_document, database_icon) and name_contains.",
        ops::list,
    );
    r.add(
        "design_get",
        Effect::ReadOnly,
        &format!(
            "Reads one design element: metadata, signature (signer, certifier, validity), native item list (types, \
             flags, sizes), the capability matrix row for its type, and optionally its DXL (dxl: \"dxl\" or \"raw\"). {SELECTOR}"
        ),
        ops::get,
    );
    r.add(
        "design_export_dxl",
        Effect::ReadOnly,
        &format!(
            "Exports one design element as DXL using the native exporter. format \"dxl\" gives Designer-style DXL; \
             \"raw\" gives <note> with every item and rich text as base64 item data (most faithful). Returns the text \
             with its SHA-256, or writes it to output_path (absolute; restricted by filesystem.allowed_dirs). {SELECTOR}"
        ),
        ops::export_dxl,
    );
    r.add(
        "design_import_dxl",
        Effect::Write,
        "Imports design elements from DXL (dxl text or input_path) with the native importer. Only design elements are \
         imported: documents, ACL and database properties in the DXL are always ignored. mode: replace_or_create \
         (default; matches existing elements by UNID), replace_only, create. LotusScript is compiled by the importer \
         unless compile_lotusscript=false. Replaced elements are snapshotted first (snapshot option). dry_run=true \
         reports the plan without importing. Every imported note is re-read and returned; the importer log is included.",
        ops::import_dxl,
    )
    .feature(Feature::DesignWrites);
    r.add(
        "design_create",
        Effect::Write,
        "Creates one design element from DXL (exactly one design element; dxl or input_path). The element gets a new \
         UNID unless keep_unid=true. The result is verified against design_type and re-read. Signature status is \
         reported; elements are never signed automatically.",
        ops::create,
    )
    .feature(Feature::DesignWrites);
    r.add(
        "design_create_resource",
        Effect::Write,
        "Creates a style sheet, file resource, image resource (.png/.gif/.jpg), JavaScript library, server \
         JavaScript library, XPage, custom control or theme from content (text, or content_base64 for binary files) \
         without writing DXL. Fails if an element of that type and name exists (change it with \
         design_update_source). Style sheets, file and image resources go through the \
         native DXL importer; XPages, custom controls, themes and JavaScript libraries are created as notes with \
         the items Domino Designer writes for them. XPages and custom controls get no generated Java classes \
         (the C API has no XPages compiler), so they do not run until built in Domino Designer. The element is not \
         signed. dry_run=true only validates.",
        domino_core::ops::resource::create_resource,
    )
    .feature(Feature::DesignWrites);
    r.add(
        "design_update",
        Effect::Write,
        &format!(
            "Replaces one design element with new DXL (full replacement: items absent from the DXL are not kept; start \
             from design_export_dxl format=raw for lossless edits). The DXL's UNID is forced to the target's so nothing \
             else can be replaced. Supports expected_revision, a pre-change snapshot, and re-reads the element; the \
             previous and new revision tokens are returned. {SELECTOR}"
        ),
        ops::update,
    )
    .feature(Feature::DesignWrites);
    r.add(
        "design_delete",
        Effect::Destructive,
        &format!(
            "Deletes one design element (NSFNoteDelete) after snapshotting it (unless snapshot=false or snapshots are \
             disabled); the snapshot_id can be passed to design_restore. Supports expected_revision. {SELECTOR}"
        ),
        ops::delete,
    )
    .feature(Feature::DesignWrites);
    r.add(
        "design_rename",
        Effect::Write,
        &format!(
            "Renames a design element and optionally replaces its aliases ($TITLE; $FileNames too for file-based \
             elements). Refuses names already used by another element of the same type. Reports signature \
             invalidation; XPages/custom controls need a rebuild after renaming. {SELECTOR}"
        ),
        ops::rename,
    )
    .feature(Feature::DesignWrites);
    r.add(
        "design_sign",
        Effect::Write,
        &format!(
            "Signs design elements with the Notes ID this server runs as (NSFNoteSign; rich-text elements also get \
             their hotspots signed) and verifies each saved signature. Select one element ({SELECTOR}), a list in \
             `elements`, or every element of `design_types`. dry_run lists the current signatures and the signer \
             without signing. Signing happens only when this tool is called; no other tool signs."
        ),
        ops::sign,
    )
    .feature(Feature::DesignWrites)
    .feature(Feature::Signing);
    r.add(
        "design_copy",
        Effect::Write,
        &format!(
            "Copies a design element within the database or into target_database_path (raw DXL export and native import, \
             so attachments and binary items are kept). The copy gets a new UNID and new_name (default \"Copy of <name>\" \
             in the same database). {SELECTOR}"
        ),
        ops::copy,
    )
    .feature(Feature::DesignWrites);
    r.add(
        "design_snapshot",
        Effect::ReadOnly,
        "Creates a recovery snapshot of design elements (elements and/or design_types; neither = the whole design) in \
         the local snapshot directory: one raw DXL file per element plus a manifest with hashes. Does not modify the \
         database. Returns the manifest with the snapshot id.",
        ops::snapshot,
    );
    r.add(
        "design_list_snapshots",
        Effect::ReadOnly,
        "Lists local design snapshots (newest first), optionally only those of database_path.",
        ops::list_snapshots,
    );
    r.add(
        "design_restore",
        Effect::Write,
        "Restores design elements from a snapshot with the native DXL importer: existing elements (same UNID) are \
         replaced, deleted ones are re-created. Refuses a database with another replica ID unless \
         allow_different_database=true. Snapshots the current state first (snapshot_current). dry_run=true shows what \
         would happen. This restores design notes individually; it is not a multi-note transaction.",
        ops::restore,
    )
    .feature(Feature::DesignWrites);
    r.add(
        "design_diff",
        Effect::ReadOnly,
        &format!(
            "Compares a design element with the same element in other_database_path, with its copy in a snapshot \
             (snapshot_id), or with given dxl. Both sides are exported and normalized (per-save metadata such as \
             noteinfo, $Revisions, $UpdatedBy and signatures removed) and a unified diff is returned (- other side, \
             + this element). {SELECTOR}"
        ),
        ops::diff,
    );
}
