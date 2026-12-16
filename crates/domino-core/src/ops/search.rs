//! Searching: formula search (`NSFSearch`), DQL (`NSFQueryDBExt2`) and full-text search
//! (`FTSearch`). Results are NoteIDs/UNIDs with optional item values; limits and time budgets
//! come from `[query]` configuration.

use std::ffi::c_void;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::database::Database;
use crate::error::{DominoError, ErrorCode, Result};
use crate::formula;
use crate::idtable::IdTable;
use crate::lmbcs::{to_lmbcs, to_lmbcs_z};
use crate::memory::{DBlock, MemBlock};
use crate::note::{Note, NoteRef};
use crate::runtime::api;
use crate::time;
use crate::util::{note_id_hex, unid_hex};
use crate::{Access, Session};

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Hit {
    pub note_id: String,
    pub unid: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified: Option<String>,
    /// Full-text relevance score (0-100), when available.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub score: Option<u8>,
    /// Requested item values (plain JSON).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub items: Option<Map<String, Value>>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct SearchResult {
    pub count: usize,
    /// More matches exist than were returned (limit reached).
    pub truncated: bool,
    pub elapsed_ms: u64,
    pub documents: Vec<Hit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_matches: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub explain: Option<String>,
}

pub(crate) fn effective_limit(s: &Session, limit: Option<usize>) -> Result<usize> {
    let q = &s.config.query;
    let l = limit.unwrap_or(q.default_limit);
    if l == 0 || l > q.max_limit {
        return Err(DominoError::invalid(format!("limit must be between 1 and {} (query.max_limit)", q.max_limit)));
    }
    Ok(l)
}

/// Builds hits for NoteIDs, reading UNID/modified via `NSFDbGetNoteInfo` and items on request.
pub(crate) fn hits(db: &Database, ids: &[(u32, Option<u8>)], items: Option<&[String]>) -> Result<Vec<Hit>> {
    let mut out = Vec::with_capacity(ids.len());
    for &(id, score) in ids {
        let mut oid = domino_sys::ORIGINATORID::default();
        let mut modified = domino_sys::TIMEDATE::default();
        let mut class = 0u16;
        // SAFETY: valid db handle and output pointers.
        let st = unsafe { api().NSFDbGetNoteInfo(db.handle(), id, &mut oid, &mut modified, &mut class) };
        if st != 0 {
            continue; // deleted between search and read
        }
        let unid = domino_sys::UNID { File: oid.File, Note: oid.Note };
        let item_values = match items {
            Some(names) if !names.is_empty() => match Note::open(db, &NoteRef::Id(id), 0) {
                Ok(note) => {
                    let mut m = Map::new();
                    for n in names {
                        if let Some(i) = note.items_named(n).first() {
                            m.insert(i.name.clone(), i.decode(note.handle()).to_simple());
                        }
                    }
                    Some(m)
                }
                Err(e) if e.code == ErrorCode::ServerUnavailable => return Err(e),
                Err(_) => None,
            },
            _ => None,
        };
        out.push(Hit { note_id: note_id_hex(id), unid: unid_hex(&unid), modified: time::to_iso(&modified), score, items: item_values });
    }
    Ok(out)
}

/// NoteIDs of all notes of the given classes (`NSFSearch` without a formula).
pub(crate) fn note_ids_by_class(db: &Database, class: u16) -> Result<Vec<u32>> {
    let mut ctx = SearchCtx { ids: Vec::new(), limit: usize::MAX, deadline: Instant::now() + Duration::from_secs(3600), truncated: false, timed_out: false };
    let mut until = domino_sys::TIMEDATE::default();
    // SAFETY: valid db handle; no formula selects every note of the class.
    let st = unsafe {
        api().NSFSearch(db.handle(), 0, std::ptr::null_mut(), 0, class, std::ptr::null_mut(), Some(search_cb), &mut ctx as *mut SearchCtx as *mut c_void, &mut until)
    };
    if st != 0 {
        return Err(DominoError::native(st, "cannot enumerate notes"));
    }
    Ok(ctx.ids)
}

// ---------------------------------------------------------------------------------------------
// Formula search
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FormulaSearchArgs {
    pub database_path: String,
    /// Selection formula, e.g. `Form = "Order" & Status = "Open"` (`SELECT` is optional).
    /// Formulas with side effects (@SetField, FIELD x :=, @MailSend, @Command, @Environment, ...)
    /// are refused.
    pub formula: String,
    pub limit: Option<usize>,
    /// Item values to return for each document.
    pub items: Option<Vec<String>>,
    /// Only documents modified after this ISO-8601 time.
    pub modified_since: Option<String>,
    /// Time budget in milliseconds (default `query.default_timeout_ms`).
    pub timeout_ms: Option<u32>,
}

struct SearchCtx {
    ids: Vec<u32>,
    limit: usize,
    deadline: Instant,
    truncated: bool,
    timed_out: bool,
}

unsafe extern "C" fn search_cb(ctx: *mut c_void, m: *mut domino_sys::SEARCH_MATCH, _summary: *mut domino_sys::ITEM_TABLE) -> u16 {
    // SAFETY: ctx is the SearchCtx passed to NSFSearch; the match may be unaligned.
    let ctx = unsafe { &mut *(ctx as *mut SearchCtx) };
    let sm = unsafe { std::ptr::read_unaligned(m) };
    if sm.SERetFlags as u32 & domino_sys::SE_FMATCH == 0 {
        return 0;
    }
    if ctx.ids.len() >= ctx.limit {
        ctx.truncated = true;
        return domino_sys::ERR_CANCEL as u16;
    }
    if Instant::now() > ctx.deadline {
        ctx.timed_out = true;
        return domino_sys::ERR_CANCEL as u16;
    }
    ctx.ids.push(sm.ID.NoteID);
    0
}

pub fn formula_search(s: &mut Session, a: FormulaSearchArgs) -> Result<SearchResult> {
    let limit = effective_limit(s, a.limit)?;
    let text = formula::selection_formula(&a.formula)?;
    let since = a.modified_since.as_deref().map(time::from_iso).transpose()?;
    let timeout = Duration::from_millis(a.timeout_ms.unwrap_or(s.config.query.default_timeout_ms) as u64);
    s.with_db(&a.database_path, Access::Read, |_, db| {
        let compiled = formula::compile_checked(&text)?;
        let started = Instant::now();
        let mut ctx = SearchCtx { ids: Vec::new(), limit, deadline: started + timeout, truncated: false, timed_out: false };
        let mut since_td = since.unwrap_or_default();
        let mut until = domino_sys::TIMEDATE::default();
        // SAFETY: valid handles; callback and context outlive the call.
        let st = unsafe {
            api().NSFSearch(
                db.handle(),
                compiled.handle(),
                std::ptr::null_mut(),
                0,
                domino_sys::NOTE_CLASS_DOCUMENT as u16,
                if since.is_some() { &mut since_td } else { std::ptr::null_mut() },
                Some(search_cb),
                &mut ctx as *mut SearchCtx as *mut c_void,
                &mut until,
            )
        };
        if st != 0 && domino_sys::err(st) as u32 != domino_sys::ERR_CANCEL {
            return Err(DominoError::native(st, "formula search failed"));
        }
        if ctx.timed_out {
            return Err(DominoError::new(
                ErrorCode::QueryTimeout,
                format!("formula search exceeded {} ms after {} matches; narrow the formula or raise timeout_ms", timeout.as_millis(), ctx.ids.len()),
            ));
        }
        let ids: Vec<(u32, Option<u8>)> = ctx.ids.iter().map(|i| (*i, None)).collect();
        let documents = hits(db, &ids, a.items.as_deref())?;
        Ok(SearchResult {
            count: documents.len(),
            truncated: ctx.truncated,
            elapsed_ms: started.elapsed().as_millis() as u64,
            documents,
            total_matches: None,
            explain: None,
        })
    })
}

// ---------------------------------------------------------------------------------------------
// DQL
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DqlArgs {
    pub database_path: String,
    /// DQL query, e.g. `Form = 'Order' and Total > 100`.
    pub query: String,
    pub limit: Option<usize>,
    pub items: Option<Vec<String>>,
    /// Named substitution values for `?name` placeholders (strings or numbers).
    #[serde(default)]
    pub arguments: Map<String, Value>,
    pub max_docs_scanned: Option<u32>,
    pub max_entries_scanned: Option<u32>,
    pub timeout_ms: Option<u32>,
    /// Refresh views used by the query before reading them (slower, current results).
    #[serde(default)]
    pub refresh_views: bool,
    /// Scan documents only; do not use views.
    #[serde(default)]
    pub no_views: bool,
    /// Also return the query plan with execution counts.
    #[serde(default)]
    pub explain: bool,
}

struct DqlOutcome {
    status: u16,
    results: Option<IdTable>,
    error: Option<String>,
    explain: Option<String>,
}

fn qargs(arguments: &Map<String, Value>) -> Result<Option<MemBlock>> {
    if arguments.is_empty() {
        return Ok(None);
    }
    let mut list: domino_sys::MEMHANDLE = 0;
    for (name, v) in arguments {
        let name = name.trim_start_matches('?');
        if name.is_empty() || name.len() >= domino_sys::MAXQARGNAMELEN as usize {
            return Err(DominoError::invalid(format!("argument name '{name}' must be 1-15 characters")));
        }
        let mut arg: domino_sys::QUEP_ARGVAL = unsafe { std::mem::zeroed() };
        let (t, text) = match v {
            Value::String(s) => (domino_sys::TYPE_TEXT, s.clone()),
            Value::Number(n) => (domino_sys::TYPE_NUMBER, n.to_string()),
            _ => return Err(DominoError::invalid(format!("argument '{name}' must be a string or number"))),
        };
        let val = to_lmbcs(&text);
        if val.len() >= arg.Value.len() {
            return Err(DominoError::invalid(format!("argument '{name}' value is too long")));
        }
        arg.type_ = t as u16;
        arg.length = val.len() as u32;
        for (i, b) in name.bytes().enumerate() {
            arg.ArgName[i] = b as i8;
        }
        for (i, b) in val.iter().enumerate() {
            arg.Value[i] = *b as i8;
        }
        // SAFETY: arg is fully initialized; the list handle is created/extended by the call.
        let st = unsafe { api().NSFQueryDBAddArgs(&mut arg, &mut list) };
        if st != 0 {
            if list != 0 {
                drop(unsafe { MemBlock::from_raw(list) });
            }
            return Err(DominoError::native(st, format!("cannot add DQL argument '{name}'")));
        }
    }
    Ok(unsafe { MemBlock::from_raw(list) })
}

fn run_dql(db: &Database, query: &str, flags: u32, limits: (u32, u32, u32), args: Option<&MemBlock>) -> DqlOutcome {
    let mut q = to_lmbcs_z(query);
    let qlen = (q.len() - 1) as u32;
    let mut results: domino_sys::DHANDLE = 0;
    let mut err: domino_sys::MEMHANDLE = 0;
    let mut explain: domino_sys::MEMHANDLE = 0;
    // SAFETY: valid db handle and buffers; returned handles are owned by the wrappers below.
    let status = unsafe {
        api().NSFQueryDBExt2(
            db.handle(),
            q.as_mut_ptr() as *mut _,
            qlen,
            flags,
            limits.0,
            limits.1,
            limits.2,
            &mut results,
            &mut err,
            &mut explain,
            args.map_or(0, |a| a.handle()),
        )
    };
    let text = |h| unsafe { MemBlock::from_raw(h) }.map(|b| b.to_string_lossy()).filter(|s| !s.trim().is_empty());
    DqlOutcome { status, results: unsafe { IdTable::from_raw(results) }, error: text(err), explain: text(explain) }
}

fn dql_error(o: &DqlOutcome) -> DominoError {
    let mut e = DominoError::native(o.status, "DQL query failed");
    if let Some(msg) = &o.error {
        e.message = format!("DQL query failed: {}", msg.trim());
        if e.code == ErrorCode::NativeApiError {
            e.code = ErrorCode::InvalidParameter;
        }
    }
    e
}

fn dql_limits(s: &Session, a: &DqlArgs) -> (u32, u32, u32) {
    let q = &s.config.query;
    (
        a.max_docs_scanned.unwrap_or(q.max_docs_scanned).min(q.max_docs_scanned),
        a.max_entries_scanned.unwrap_or(q.max_entries_scanned).min(q.max_entries_scanned),
        a.timeout_ms.unwrap_or(q.default_timeout_ms),
    )
}

pub fn dql_query(s: &mut Session, a: DqlArgs) -> Result<SearchResult> {
    let limit = effective_limit(s, a.limit)?;
    let limits = dql_limits(s, &a);
    let mut flags = 0u32;
    if a.refresh_views {
        flags |= domino_sys::QUEP_VIEWREFRESH;
    }
    if a.no_views {
        flags |= domino_sys::QUEP_NOVIEWS;
    }
    if a.explain {
        flags |= domino_sys::QUEP_EXPLAIN;
    }
    s.with_db(&a.database_path, Access::Read, |_, db| {
        let args = qargs(&a.arguments)?;
        let started = Instant::now();
        let o = run_dql(db, &a.query, flags, limits, args.as_ref());
        if o.status != 0 {
            return Err(dql_error(&o));
        }
        let all = o.results.as_ref().map(|t| t.ids()).unwrap_or_default();
        let total = all.len();
        let ids: Vec<(u32, Option<u8>)> = all.iter().take(limit).map(|i| (*i, None)).collect();
        let documents = hits(db, &ids, a.items.as_deref())?;
        Ok(SearchResult {
            count: documents.len(),
            truncated: total > limit,
            elapsed_ms: started.elapsed().as_millis() as u64,
            documents,
            total_matches: Some(total),
            explain: o.explain,
        })
    })
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DqlTextArgs {
    pub database_path: String,
    pub query: String,
    #[serde(default)]
    pub arguments: Map<String, Value>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct DqlExplainResult {
    pub plan: String,
    /// The query was executed to produce the plan (results discarded). The 14.5.1 runtime
    /// returns no explain output in plan-only mode (QUEP_NO_EXEC).
    pub executed: bool,
    pub total_matches: usize,
}

pub fn dql_explain(s: &mut Session, a: DqlTextArgs) -> Result<DqlExplainResult> {
    let q = &s.config.query;
    let limits = (q.max_docs_scanned, q.max_entries_scanned, q.default_timeout_ms);
    s.with_db(&a.database_path, Access::Read, |_, db| {
        let args = qargs(&a.arguments)?;
        let o = run_dql(db, &a.query, domino_sys::QUEP_EXPLAIN, limits, args.as_ref());
        if o.status != 0 {
            return Err(dql_error(&o));
        }
        Ok(DqlExplainResult {
            plan: o.explain.clone().unwrap_or_default(),
            executed: true,
            total_matches: o.results.as_ref().map(|t| t.len()).unwrap_or(0),
        })
    })
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct DqlValidateResult {
    pub valid: bool,
    pub message: Option<String>,
    pub native_status: Option<u16>,
}

pub fn dql_validate(s: &mut Session, a: DqlTextArgs) -> Result<DqlValidateResult> {
    let q = &s.config.query;
    let limits = (q.max_docs_scanned, q.max_entries_scanned, q.default_timeout_ms);
    s.with_db(&a.database_path, Access::Read, |_, db| {
        let args = qargs(&a.arguments)?;
        let o = run_dql(db, &a.query, domino_sys::QUEP_PARSEONLY, limits, args.as_ref());
        if o.status == 0 {
            return Ok(DqlValidateResult { valid: true, message: None, native_status: None });
        }
        let e = dql_error(&o);
        if e.code == ErrorCode::ServerUnavailable || e.code == ErrorCode::AccessDenied {
            return Err(e);
        }
        Ok(DqlValidateResult { valid: false, message: Some(e.message), native_status: e.native_status })
    })
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DqlCatalogArgs {
    pub database_path: String,
    /// Only refresh an existing catalog (does not create one). Default false: rebuild, which
    /// also creates a missing catalog.
    #[serde(default)]
    pub refresh_only: bool,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct DqlCatalogResult {
    pub mode: &'static str,
    pub elapsed_ms: u64,
}

pub fn dql_catalog(s: &mut Session, a: DqlCatalogArgs) -> Result<DqlCatalogResult> {
    let q = &s.config.query;
    let limits = (q.max_docs_scanned, q.max_entries_scanned, q.default_timeout_ms.max(60_000));
    s.with_db(&a.database_path, Access::Write, |_, db| {
        let flag = if a.refresh_only { domino_sys::QUEP_DSGNCATREFRESH } else { domino_sys::QUEP_DSGNCATREBUILD };
        let started = Instant::now();
        // The catalog flags take effect only when a query is executed (not with QUEP_NO_EXEC); a
        // UNID lookup that matches nothing is executed as the cheapest possible query.
        let o = run_dql(db, "@DocumentUniqueID = '00000000000000000000000000000000'", flag, limits, None);
        if o.status != 0 {
            return Err(dql_error(&o));
        }
        Ok(DqlCatalogResult {
            mode: if a.refresh_only { "refresh" } else { "rebuild" },
            elapsed_ms: started.elapsed().as_millis() as u64,
        })
    })
}

// ---------------------------------------------------------------------------------------------
// Full-text search
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Default, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FtSort {
    #[default]
    Relevance,
    ModifiedDescending,
    ModifiedAscending,
    CreatedDescending,
    CreatedAscending,
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FtSearchArgs {
    pub database_path: String,
    /// Full-text query, e.g. `invoice AND [Form] = Order`, `"exact phrase"`, `budget*`.
    pub query: String,
    pub limit: Option<usize>,
    pub items: Option<Vec<String>>,
    #[serde(default)]
    pub sort: FtSort,
    #[serde(default)]
    pub fuzzy: bool,
    #[serde(default)]
    pub stem_words: bool,
}

pub fn ft_search(s: &mut Session, a: FtSearchArgs) -> Result<SearchResult> {
    let limit = effective_limit(s, a.limit)?.min(u16::MAX as usize);
    s.with_db(&a.database_path, Access::Read, |_, db| {
        let mut options = domino_sys::FT_SEARCH_SCORES;
        options |= match a.sort {
            FtSort::Relevance => 0,
            FtSort::ModifiedDescending => domino_sys::FT_SEARCH_SORT_DATE,
            FtSort::ModifiedAscending => domino_sys::FT_SEARCH_SORT_DATE | domino_sys::FT_SEARCH_SORT_ASCEND,
            FtSort::CreatedDescending => domino_sys::FT_SEARCH_SORT_DATE | domino_sys::FT_SEARCH_SORT_DATE_CREATED,
            FtSort::CreatedAscending => {
                domino_sys::FT_SEARCH_SORT_DATE | domino_sys::FT_SEARCH_SORT_DATE_CREATED | domino_sys::FT_SEARCH_SORT_ASCEND
            }
        };
        if a.fuzzy {
            options |= domino_sys::FT_SEARCH_FUZZY;
        }
        if a.stem_words {
            options |= domino_sys::FT_SEARCH_STEM_WORDS;
        }
        let started = Instant::now();
        let mut hsearch: domino_sys::DHANDLE = 0;
        // SAFETY: output pointer.
        crate::error::check(unsafe { api().FTOpenSearch(&mut hsearch) }, || "FTOpenSearch".into())?;
        let mut q = to_lmbcs_z(&a.query);
        let mut num = 0u32;
        let mut hres: domino_sys::DHANDLE = 0;
        // SAFETY: valid db and search handles; results handle freed by DBlock.
        let st = unsafe {
            api().FTSearch(db.handle(), &mut hsearch, 0, q.as_mut_ptr() as *mut _, options, limit as u16, 0, &mut num, std::ptr::null_mut(), &mut hres)
        };
        // SAFETY: close the search handle opened above.
        unsafe { api().FTCloseSearch(hsearch) };
        let block = unsafe { DBlock::from_raw(hres) };
        if st != 0 {
            let mut e = DominoError::native(st, "full-text search failed");
            if domino_sys::err(st) as u32 == domino_sys::ERR_FT_NOT_INDEXED {
                e.message = "the database has no full-text index; create one with database_ft_index".into();
            }
            return Err(e);
        }
        let mut ids: Vec<(u32, Option<u8>)> = Vec::new();
        if let Some(b) = &block {
            b.with_bytes(b.size().unwrap_or(0), |buf| {
                if buf.len() < 8 {
                    return;
                }
                let n = u32::from_le_bytes(buf[0..4].try_into().unwrap()) as usize;
                let flags = u16::from_le_bytes(buf[4..6].try_into().unwrap()) as u32;
                let ids_end = 8 + n * 4;
                for i in 0..n {
                    let o = 8 + i * 4;
                    let Some(id) = buf.get(o..o + 4) else { break };
                    let score = if flags & domino_sys::FT_RESULTS_SCORES != 0 { buf.get(ids_end + i).copied() } else { None };
                    ids.push((u32::from_le_bytes(id.try_into().unwrap()), score));
                }
            });
        }
        let documents = hits(db, &ids, a.items.as_deref())?;
        Ok(SearchResult {
            count: documents.len(),
            truncated: num as usize >= limit,
            elapsed_ms: started.elapsed().as_millis() as u64,
            documents,
            total_matches: None,
            explain: None,
        })
    })
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FtIndexArgs {
    pub database_path: String,
    /// Rebuild the index from scratch.
    #[serde(default)]
    pub rebuild: bool,
    /// Index attachments.
    #[serde(default)]
    pub attachments: bool,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct FtIndexResult {
    pub documents_added: u32,
    pub documents_updated: u32,
    pub documents_deleted: u32,
    pub bytes_indexed: u32,
    pub last_indexed: Option<String>,
    pub elapsed_ms: u64,
}

pub fn ft_index(s: &mut Session, a: FtIndexArgs) -> Result<FtIndexResult> {
    s.with_db(&a.database_path, Access::Write, |_, db| {
        let mut opts = 0u32;
        if a.rebuild {
            opts |= domino_sys::FT_INDEX_REINDEX;
        }
        if a.attachments {
            opts |= domino_sys::FT_INDEX_ATT;
        }
        let mut stats = domino_sys::FT_INDEX_STATS::default();
        let started = Instant::now();
        // SAFETY: valid db handle; no stop-word file; stats output.
        crate::error::check(unsafe { api().FTIndex(db.handle(), opts as u16, std::ptr::null_mut(), &mut stats) }, || {
            "full-text indexing failed".into()
        })?;
        let mut last = domino_sys::TIMEDATE::default();
        // SAFETY: valid db handle and output.
        let last = if unsafe { api().FTGetLastIndexTime(db.handle(), &mut last) } == 0 { time::to_iso(&last) } else { None };
        Ok(FtIndexResult {
            documents_added: stats.DocsAdded,
            documents_updated: stats.DocsUpdated,
            documents_deleted: stats.DocsDeleted,
            bytes_indexed: stats.BytesIndexed,
            last_indexed: last,
            elapsed_ms: started.elapsed().as_millis() as u64,
        })
    })
}
