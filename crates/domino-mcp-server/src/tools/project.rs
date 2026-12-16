use domino_core::ops::project as ops;

use crate::registry::{Effect, Feature, Registry};

pub fn register(r: &mut Registry) {
    r.add(
        "project_init",
        Effect::Write,
        "Creates a domino-project.toml in an absolute directory (subject to filesystem.allowed_dirs), usually the root \
         of a Git working copy, that ties the directory to a database. The file spells out the Designer-style layout \
         ([layout.directories]: directory = design type(s), e.g. \"Forms\" = \"form\", \"Resources/Files\" = \
         \"file_resource\") so it can be edited, plus sync defaults. With export=true (default) the database's design is \
         exported into the source root as a first pull. Refuses to replace an existing project file unless \
         overwrite=true. Never runs Git.",
        ops::init,
    );
    r.add(
        "project_status",
        Effect::ReadOnly,
        "Shows what project_sync would do for a project, without writing: every element whose files and database \
         version differ (modified_in_files, modified_in_database, conflict, only_in_files, only_in_database, \
         deleted_in_files, deleted_in_database), new files in layout directories that would be created, files that \
         are not handled, and the planned action for each in the given direction. Renames and deletions it cannot \
         decide are listed as questions; decisions shows the plan with answers. include_diffs adds unified diffs.",
        ops::status,
    );
    r.add(
        "project_sync",
        Effect::Write,
        "Syncs a project's source tree with its database. push (files → database) imports changed files, creates \
         elements for new files dropped into layout directories (.dxl of any element; .lss, .js, .jss, .css, .xsp, \
         .theme, images and other files as libraries and resources) and, with delete=true, deletes elements whose \
         files were removed. pull (database → files) exports database changes and, with delete=true, removes the files \
         of deleted elements. both does each where only one side changed. Elements changed on both sides follow \
         conflicts: skip (default), files or database. Imported elements are re-exported so files and manifest record \
         what the database holds; changing the layout moves files. Per-database sync state in the project's state \
         directory is the base of the comparison, so one committed manifest works with several databases. Replaced \
         and deleted elements are snapshotted. A file renamed in a layout directory renames its element (same UNID) \
         when its content is unchanged. When a new file may be an edited rename, or an element's files were removed \
         without delete=true, the elements are skipped and listed in questions: ask the user, then sync again with \
         decisions ({decision: rename, from, to}, {decision: create, file}, {decision: delete, file} or {decision: \
         restore, file}). dry_run=true only reports; paths limits the sync to some files.",
        ops::sync,
    )
    .feature(Feature::DesignWrites);
}
