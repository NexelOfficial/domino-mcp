use domino_core::ops::srcctl as ops;

use crate::registry::{Effect, Feature, Registry};

pub fn register(r: &mut Registry) {
    r.add(
        "application_export_source",
        Effect::Write,
        "Exports the database design to an absolute local directory (subject to filesystem.allowed_dirs) as \
         ordinary files for version control: manifest.json plus design/<Forms|Views|Code/ScriptLibraries|...>/. \
         Forms, views, agents and other elements whose code lives in their design are one normalized Designer DXL \
         file; script libraries, XPages, custom controls, style sheets, file resources and themes are their source \
         file (.lss, .js, .jss, .xsp, .xsp-config, .css, ...; LotusScript as Designer shows it, without section \
         markers); images, icons and other elements are raw DXL. Element files hold only content: each directory's \
         metadata.dxl holds the elements' names, aliases, UNIDs, flags and other items. Output is deterministic: note info, update history, signatures, compiled \
         object code and agent run data are left out, files are written only when their bytes change, and a full \
         export removes only files the previous manifest listed. design_types or elements export a subset and merge \
         the manifest. Does not change the database and never runs Git. The layout is modeled on, but not \
         compatible with, Domino Designer on-disk projects.",
        ops::export_source,
    );
    r.add(
        "application_diff",
        Effect::ReadOnly,
        "Compares a directory from application_export_source with the database. Each element gets a status from the \
         files, the database and the content hash recorded at export: unchanged, modified_in_files, \
         modified_in_database, conflict (both changed), only_in_files or only_in_database. Changed text files come \
         with a unified diff from the database (old) to the files (new); binary files report sizes. Read-only.",
        ops::diff_source,
    );
    r.add(
        "application_import_preview",
        Effect::ReadOnly,
        "Dry run of application_import_source: what would be created, updated or skipped and why, plus validation of \
         the files (manifest format version, well-formed DXL, UTF-8 source, files present) and a warning when the \
         files come from another replica. include_diffs=true adds the unified diffs of each change. Writes nothing.",
        ops::import_preview,
    );
    r.add(
        "application_import_source",
        Effect::Write,
        "Imports a directory from application_export_source into the database. Creates elements that are only in the \
         files and updates elements changed in the files; elements changed in the database since the export \
         (modified_in_database, conflict) are skipped unless force=true; nothing is ever deleted. DXL files go \
         through the native DXL importer with documents, ACL and database properties ignored; source files are \
         written into their native items and LotusScript is compiled (compile_lotusscript). Replaced elements are \
         snapshotted first (snapshot, default snapshots.enabled). Each element is re-exported afterwards and \
         `verified` says whether it matches the files. Imported elements are unsigned: sign them with design_sign \
         where needed. dry_run=true only reports. Stops before the next element if a write's outcome is unknown.",
        ops::import_source,
    )
    .feature(Feature::DesignWrites);
}
