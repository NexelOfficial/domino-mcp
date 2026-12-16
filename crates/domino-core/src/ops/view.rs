//! View and folder operations.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::database::Database;
use crate::error::{DominoError, Result, check};
use crate::idtable::IdTable;
use crate::item::ItemValue;
use crate::note::{Note, NoteRef};
use crate::ops::search::{effective_limit, note_ids_by_class};
use crate::runtime::api;
use crate::view::{self, Collection, Entry, ViewFormat};
use crate::{Access, Session};

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct ViewSummary {
    pub name: String,
    pub aliases: Vec<String>,
    pub note_id: String,
    pub unid: String,
    /// view, folder, navigator or shared_column.
    pub kind: String,
    pub is_private: bool,
    pub modified: Option<String>,
}

fn summarize(note: &Note) -> ViewSummary {
    let (name, aliases) = view::design_names(note);
    let flags = note.get_text("$Flags", "").unwrap_or_default();
    let kind = crate::design::classify(note.class(), &flags).as_str().to_string();
    let s = note.summary();
    ViewSummary {
        name,
        aliases,
        note_id: s.note_id,
        unid: s.unid,
        kind,
        is_private: flags.contains('V') || flags.contains('p'),
        modified: s.modified,
    }
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListArgs {
    pub database_path: String,
    /// Include folders (default true).
    #[serde(default = "yes")]
    pub include_folders: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ListResult {
    pub count: usize,
    pub views: Vec<ViewSummary>,
}

pub fn list(s: &mut Session, a: ListArgs) -> Result<ListResult> {
    s.with_db(&a.database_path, Access::Read, |_, db| {
        let mut views = Vec::new();
        for id in note_ids_by_class(db, domino_sys::NOTE_CLASS_VIEW as u16)? {
            let Ok(note) = Note::open(db, &NoteRef::Id(id), domino_sys::OPEN_SUMMARY) else { continue };
            let v = summarize(&note);
            if v.kind == "folder" && !a.include_folders {
                continue;
            }
            views.push(v);
        }
        views.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        Ok(ListResult { count: views.len(), views })
    })
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ViewArgs {
    pub database_path: String,
    /// View or folder name, alias, NoteID or UNID.
    pub view: String,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ViewInfo {
    #[serde(flatten)]
    pub summary: ViewSummary,
    pub selection_formula: Option<String>,
    #[serde(flatten)]
    pub format: ViewFormat,
    pub document_count: Option<u32>,
}

fn selection_formula(note: &Note) -> Option<String> {
    let item = note.items_named("$FORMULA").into_iter().next()?;
    crate::formula::decompile(&item.raw(), true).ok()
}

pub fn info(s: &mut Session, a: ViewArgs) -> Result<ViewInfo> {
    s.with_db(&a.database_path, Access::Read, |_, db| {
        let id = view::find_view(db, &a.view)?;
        let note = Note::open(db, &NoteRef::Id(id), 0)?;
        let format = view::view_format(&note)?;
        let document_count = Collection::open(db, id, false).and_then(|c| c.doc_count()).ok();
        Ok(ViewInfo { summary: summarize(&note), selection_formula: selection_formula(&note), format, document_count })
    })
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EntriesArgs {
    pub database_path: String,
    /// View or folder name, alias, NoteID or UNID.
    pub view: String,
    /// Entries to skip (in navigation order).
    #[serde(default)]
    pub offset: u32,
    pub limit: Option<usize>,
    /// Include category rows (default false: documents only).
    #[serde(default)]
    pub include_categories: bool,
    /// Bring the view index up to date before reading (default true).
    #[serde(default = "yes")]
    pub update_index: bool,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct EntriesResult {
    pub view: String,
    pub columns: Vec<String>,
    pub offset: u32,
    pub count: usize,
    pub more: bool,
    pub entries: Vec<Entry>,
}

fn read_page(c: &Collection, offset: u32, limit: usize, nav: u16, columns: &[view::ColumnInfo]) -> Result<(Vec<Entry>, bool)> {
    let mut pos = domino_sys::COLLECTIONPOSITION::default();
    let mut out: Vec<Entry> = Vec::new();
    let mut skip = offset + 1;
    let mut more = true;
    while out.len() < limit && more {
        let want = (limit - out.len()).min(1000) as u32;
        let (mut entries, m) = c.read(&mut pos, nav, skip, nav, want, columns)?;
        more = m;
        if entries.is_empty() {
            break;
        }
        out.append(&mut entries);
        skip = 1;
    }
    let has_more = more || out.len() > limit;
    out.truncate(limit);
    Ok((out, has_more))
}

pub fn entries(s: &mut Session, a: EntriesArgs) -> Result<EntriesResult> {
    let limit = effective_limit(s, a.limit)?;
    s.with_db(&a.database_path, Access::Read, |_, db| {
        let id = view::find_view(db, &a.view)?;
        let note = Note::open(db, &NoteRef::Id(id), 0)?;
        let format = view::view_format(&note)?;
        let c = Collection::open(db, id, a.update_index)?;
        let nav = if a.include_categories { domino_sys::NAVIGATE_NEXT } else { domino_sys::NAVIGATE_NEXT_NONCATEGORY } as u16;
        let (entries, more) = read_page(&c, a.offset, limit, nav, &format.columns)?;
        Ok(EntriesResult {
            view: view::design_names(&note).0,
            columns: format.columns.iter().map(|c| c.label.clone()).collect(),
            offset: a.offset,
            count: entries.len(),
            more,
            entries,
        })
    })
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FindArgs {
    pub database_path: String,
    pub view: String,
    /// Key values for the first sorted columns, in order: strings, numbers or
    /// `{"type":"datetime","value":"..."}`.
    pub keys: Vec<Value>,
    /// Match keys as prefixes (text only).
    #[serde(default)]
    pub partial: bool,
    #[serde(default)]
    pub case_sensitive: bool,
    pub limit: Option<usize>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct FindResult {
    pub view: String,
    pub columns: Vec<String>,
    pub total_matches: u32,
    pub count: usize,
    pub entries: Vec<Entry>,
}

pub fn find_by_key(s: &mut Session, a: FindArgs) -> Result<FindResult> {
    let limit = effective_limit(s, a.limit)?;
    let keys: Vec<ItemValue> = a.keys.iter().map(ItemValue::from_simple).collect::<Result<_>>()?;
    s.with_db(&a.database_path, Access::Read, |_, db| {
        let id = view::find_view(db, &a.view)?;
        let note = Note::open(db, &NoteRef::Id(id), 0)?;
        let format = view::view_format(&note)?;
        if !format.columns.iter().any(|c| c.sorted) {
            return Err(DominoError::invalid("the view has no sorted column; key lookups need a sorted first column"));
        }
        let c = Collection::open(db, id, true)?;
        let name = view::design_names(&note).0;
        let columns = format.columns.iter().map(|c| c.label.clone()).collect();
        let Some((mut pos, num)) = c.find_by_key(&keys, a.partial, a.case_sensitive)? else {
            return Ok(FindResult { view: name, columns, total_matches: 0, count: 0, entries: vec![] });
        };
        let want = (num as usize).min(limit) as u32;
        let (entries, _) =
            c.read(&mut pos, domino_sys::NAVIGATE_CURRENT as u16, 0, domino_sys::NAVIGATE_NEXT as u16, want, &format.columns)?;
        let entries: Vec<Entry> = entries.into_iter().filter(|e| !e.is_category).collect();
        Ok(FindResult { view: name, columns, total_matches: num, count: entries.len(), entries })
    })
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct RefreshResult {
    pub view: String,
    pub document_count: Option<u32>,
}

pub fn refresh(s: &mut Session, a: ViewArgs) -> Result<RefreshResult> {
    s.with_db(&a.database_path, Access::Read, |_, db| {
        let id = view::find_view(db, &a.view)?;
        let note = Note::open(db, &NoteRef::Id(id), domino_sys::OPEN_SUMMARY)?;
        let c = Collection::open(db, id, false)?;
        c.update()?;
        Ok(RefreshResult { view: view::design_names(&note).0, document_count: c.doc_count().ok() })
    })
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FolderArgs {
    pub database_path: String,
    /// Folder name, alias, NoteID or UNID.
    pub folder: String,
    #[serde(default)]
    pub note_ids: Vec<String>,
    #[serde(default)]
    pub unids: Vec<String>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct FolderResult {
    pub folder: String,
    pub documents: usize,
    pub folder_document_count: Option<u32>,
}

fn folder_id(db: &Database, folder: &str) -> Result<(u32, String)> {
    let id = view::find_view(db, folder)?;
    let note = Note::open(db, &NoteRef::Id(id), domino_sys::OPEN_SUMMARY)?;
    let flags = note.get_text("$Flags", "").unwrap_or_default();
    if !flags.contains('F') {
        return Err(DominoError::invalid(format!("'{folder}' is a view, not a folder")));
    }
    Ok((id, view::design_names(&note).0))
}

fn id_table(db: &Database, a: &FolderArgs) -> Result<IdTable> {
    let mut t = IdTable::new()?;
    for r in a.note_ids.iter().map(|id| NoteRef::from_args(Some(id), None)).chain(a.unids.iter().map(|u| NoteRef::from_args(None, Some(u)))) {
        let note = Note::open(db, &r?, domino_sys::OPEN_SUMMARY)?;
        t.insert(note.id())?;
    }
    if t.is_empty() {
        return Err(DominoError::invalid("give note_ids and/or unids"));
    }
    Ok(t)
}

fn folder_change(s: &mut Session, a: FolderArgs, add: bool) -> Result<FolderResult> {
    s.with_db(&a.database_path, Access::Write, |_, db| {
        let (fid, name) = folder_id(db, &a.folder)?;
        let table = id_table(db, &a)?;
        // SAFETY: valid handles; the folder is in the same database.
        let st = unsafe {
            if add {
                api().FolderDocAdd(db.handle(), db.handle(), fid, table.handle(), 0)
            } else {
                api().FolderDocRemove(db.handle(), db.handle(), fid, table.handle(), 0)
            }
        };
        check(st, || format!("cannot {} folder '{name}'", if add { "add documents to" } else { "remove documents from" }))?;
        let mut count = 0u32;
        // SAFETY: valid handles and output.
        let count = (unsafe { api().FolderDocCount(db.handle(), db.handle(), fid, 0, &mut count) } == 0).then_some(count);
        Ok(FolderResult { folder: name, documents: table.len(), folder_document_count: count })
    })
}

pub fn folder_add(s: &mut Session, a: FolderArgs) -> Result<FolderResult> {
    folder_change(s, a, true)
}

pub fn folder_remove(s: &mut Session, a: FolderArgs) -> Result<FolderResult> {
    folder_change(s, a, false)
}

