//! The dedicated native worker thread.
//!
//! One thread initializes the runtime with `NotesInitExtended`, owns every native handle, runs
//! all native operations serially, closes idle database handles, and finally calls
//! `NotesTerm`. Other threads submit closures through a bounded channel and receive results
//! over a per-request channel; native handles never leave the worker thread (they are `!Send`).
//!
//! Idle cleanup runs between operations: the loop waits for either the next request or the
//! next idle deadline. A native call that runs longer than the idle timeout delays cleanup of
//! other handles until it returns; its own handle is active and is never closed underneath it.
//! Native calls cannot be interrupted safely, so the thread is never killed.

use std::panic::AssertUnwindSafe;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::thread::JoinHandle;
use std::time::Instant;

use serde::Serialize;

use crate::capabilities::{self, SymbolCapability};
use crate::config::{Access, CoreConfig};
use crate::database::Database;
use crate::database_path::DatabasePath;
use crate::error::{DominoError, ErrorCode, Result};
use crate::handle_cache::HandleCache;
use crate::identity::{self, Identity};
use crate::runtime::{self, RuntimeInfo, RuntimeLocation, RuntimeVersion};

type Job = Box<dyn FnOnce(&mut Session) + Send + 'static>;

enum Msg {
    Job(Job),
    Shutdown,
}

/// Result of runtime discovery and initialization, available even when it failed.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct StartupReport {
    pub location: Option<RuntimeLocation>,
    pub library_version: Option<RuntimeVersion>,
    pub initialized: bool,
    pub runtime: Option<RuntimeInfo>,
    pub identity: Option<Identity>,
    pub identity_error: Option<DominoError>,
    pub error: Option<DominoError>,
    pub symbols: Vec<SymbolCapability>,
    pub init_duration_ms: u64,
}

pub struct Worker {
    tx: Option<SyncSender<Msg>>,
    thread: Option<JoinHandle<()>>,
    startup: StartupReport,
}

/// Per-operation metadata reported in responses.
#[derive(Debug, Clone, Default, Serialize, schemars::JsonSchema)]
pub struct JobMeta {
    pub database_handle_reused: Option<bool>,
}

/// State owned by the worker thread and passed to every operation.
pub struct Session {
    pub config: CoreConfig,
    pub cache: HandleCache<Rc<Database>>,
    pub startup: StartupReport,
    meta: JobMeta,
}

impl Session {
    fn new(config: CoreConfig, startup: StartupReport) -> Self {
        let cache = HandleCache::new(config.idle_timeout, config.max_open_databases);
        Self { config, cache, startup, meta: JobMeta::default() }
    }

    pub fn take_meta(&mut self) -> JobMeta {
        std::mem::take(&mut self.meta)
    }

    /// Runs `f` with the cached handle for `path`, opening it on first use and resetting its
    /// idle timer. If a reused handle turns out to be stale (server connection lost), it is
    /// discarded; read operations are retried once with a fresh handle, writes never are.
    pub fn with_db<R>(
        &mut self,
        path: &str,
        access: Access,
        mut f: impl FnMut(&mut Session, &Database) -> Result<R>,
    ) -> Result<R> {
        let dbpath = DatabasePath::parse(path)?;
        let key = dbpath.cache_key();
        self.config.policy.check(&key, access)?;
        let mut retried = false;
        loop {
            let (db, reused) = {
                let (entry, reused) =
                    self.cache.acquire(&key, path, Instant::now(), || Database::open(&dbpath).map(Rc::new))?;
                if !reused {
                    entry.resolved_path = entry.handle.native_paths().ok().map(|(_, expanded)| expanded);
                }
                (entry.handle.clone(), reused)
            };
            if self.meta.database_handle_reused.is_none() {
                self.meta.database_handle_reused = Some(reused);
            }
            let result = f(self, &db);
            self.cache.release(&key, Instant::now());
            match result {
                Err(e) if reused && is_stale_handle_error(&e) => {
                    drop(db);
                    let _ = self.cache.remove(&key);
                    tracing::warn!(path, error = %e, "discarded stale database handle");
                    if access == Access::Read && !retried {
                        retried = true;
                        continue;
                    }
                    return Err(e);
                }
                other => return other,
            }
        }
    }

    /// Closes the cached handle for a database before it is deleted or replaced.
    pub fn invalidate(&mut self, path: &DatabasePath) -> Result<bool> {
        let key = path.cache_key();
        match self.cache.remove(&key) {
            Ok(entry) => Ok(entry.is_some()),
            Err(()) => Err(DominoError::new(
                ErrorCode::InvalidParameter,
                format!("database '{}' is in use by another operation", path.display()),
            )),
        }
    }

    fn expire_idle(&mut self) {
        for e in self.cache.expire(Instant::now()) {
            tracing::info!(path = %e.requested_path, "closing idle database handle");
            drop(e);
        }
    }

    /// After each job no operation can still be active on this single thread; this restores
    /// the invariant if an operation panicked before releasing its handle.
    fn reset_active(&mut self) {
        let now = Instant::now();
        for s in self.cache.status(now) {
            if s.active_operations > 0 {
                if let Some(e) = self.cache.get_mut(&s.key) {
                    e.active = 0;
                    e.last_used = now;
                }
            }
        }
    }
}

fn is_stale_handle_error(e: &DominoError) -> bool {
    e.code == ErrorCode::ServerUnavailable
}

impl Worker {
    /// Starts the worker thread and initializes the runtime on it. Never fails: runtime
    /// problems are recorded in [`Worker::startup`] and returned by every subsequent call.
    pub fn start(config: CoreConfig) -> Worker {
        let (tx, rx) = sync_channel::<Msg>(64);
        let (init_tx, init_rx) = sync_channel::<StartupReport>(1);
        let thread = std::thread::Builder::new()
            .name("domino-worker".into())
            .stack_size(16 * 1024 * 1024)
            .spawn(move || worker_main(config, rx, init_tx))
            .expect("failed to spawn domino worker thread");
        let startup = init_rx.recv().unwrap_or_else(|_| StartupReport {
            location: None,
            library_version: None,
            initialized: false,
            runtime: None,
            identity: None,
            identity_error: None,
            error: Some(DominoError::new(ErrorCode::RuntimeInitializationFailed, "worker thread exited during startup")),
            symbols: vec![],
            init_duration_ms: 0,
        });
        Worker { tx: Some(tx), thread: Some(thread), startup }
    }

    pub fn startup(&self) -> &StartupReport {
        &self.startup
    }

    /// Runs `f` on the worker thread and waits for its result.
    pub fn call<R: Send + 'static>(&self, f: impl FnOnce(&mut Session) -> R + Send + 'static) -> Result<R> {
        if let Some(e) = &self.startup.error {
            return Err(e.clone());
        }
        let tx = self.tx.as_ref().ok_or_else(|| DominoError::internal("worker stopped"))?;
        let (rtx, rrx) = sync_channel::<R>(1);
        let job: Job = Box::new(move |s| {
            let r = f(s);
            let _ = rtx.send(r);
        });
        tx.send(Msg::Job(job)).map_err(|_| DominoError::internal("worker stopped"))?;
        rrx.recv().map_err(|_| DominoError::internal("the operation panicked on the worker thread; see the log"))
    }

    /// Closes all handles, terminates the runtime and joins the thread.
    pub fn shutdown(mut self) {
        self.stop();
    }

    fn stop(&mut self) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(Msg::Shutdown);
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop();
    }
}

fn worker_main(config: CoreConfig, rx: Receiver<Msg>, init_tx: SyncSender<StartupReport>) {
    let started = Instant::now();
    let mut report = StartupReport {
        location: None,
        library_version: None,
        initialized: false,
        runtime: None,
        identity: None,
        identity_error: None,
        error: None,
        symbols: vec![],
        init_duration_ms: 0,
    };

    let init = (|| -> Result<()> {
        let loc = runtime::discover(&config.runtime)?;
        report.library_version = runtime::library_version(&loc.library_path);
        report.location = Some(loc.clone());
        let api = runtime::load(&loc)?;
        report.symbols = capabilities::detect_symbols(api);
        if let Some(missing) = capabilities::missing_required(&report.symbols) {
            return Err(DominoError::new(
                ErrorCode::RuntimeInitializationFailed,
                format!("the runtime is missing required C API functions: {}", missing.join(", ")),
            ));
        }
        runtime::initialize(&config.runtime, &loc)?;
        report.initialized = true;
        runtime::unlock_id(&config.runtime)?;
        match identity::current() {
            Ok(id) => report.identity = Some(id),
            Err(e) => report.identity_error = Some(e),
        }
        report.runtime = Some(RuntimeInfo {
            library_path: loc.library_path.clone(),
            program_dir: loc.program_dir.clone(),
            location_source: loc.source,
            data_dir: runtime::data_directory(),
            notes_ini: config.runtime.notes_ini.as_ref().map(|p| p.display().to_string()),
            version: report.library_version.clone(),
            identity: report.identity.as_ref().map(|i| i.canonical_name.clone()),
        });
        Ok(())
    })();
    if let Err(e) = init {
        report.error = Some(e);
    }
    report.init_duration_ms = started.elapsed().as_millis() as u64;
    let initialized = report.initialized;
    let failed = report.error.is_some();
    let _ = init_tx.send(report.clone());
    if failed {
        if initialized {
            runtime::terminate();
        }
        return;
    }

    let mut session = Session::new(config, report);
    loop {
        let msg = match session.cache.next_deadline() {
            Some(deadline) => match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(m) => Some(m),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => Some(Msg::Shutdown),
            },
            None => Some(rx.recv().unwrap_or(Msg::Shutdown)),
        };
        match msg {
            Some(Msg::Job(job)) => {
                if std::panic::catch_unwind(AssertUnwindSafe(|| job(&mut session))).is_err() {
                    tracing::error!("an operation panicked on the domino worker thread");
                }
                session.reset_active();
            }
            Some(Msg::Shutdown) => break,
            None => {}
        }
        session.expire_idle();
    }
    let open = session.cache.drain();
    tracing::info!(count = open.len(), "closing database handles for shutdown");
    drop(open);
    drop(session);
    runtime::terminate();
    tracing::info!("Notes runtime terminated");
}
