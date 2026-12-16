//! Idle-expiring cache of open database handles.
//!
//! The cache is generic over the handle type and takes the current monotonic time as an
//! argument, so its expiration logic is unit-tested without a Notes runtime or real waiting.
//! Handles are closed by dropping them; the cache never drops a handle whose active-operation
//! count is non-zero.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde::Serialize;

pub const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(300);

pub struct CacheEntry<H> {
    pub key: String,
    pub requested_path: String,
    pub resolved_path: Option<String>,
    pub handle: H,
    pub opened_at: Instant,
    pub last_used: Instant,
    pub active: u32,
    pub use_count: u64,
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct CacheEntryStatus {
    pub key: String,
    pub requested_path: String,
    pub resolved_path: Option<String>,
    pub open: bool,
    pub active_operations: u32,
    pub use_count: u64,
    pub opened_seconds_ago: f64,
    pub idle_seconds: f64,
    /// Seconds until the handle is closed if no further request arrives (null while active).
    pub remaining_lifetime_seconds: Option<f64>,
}

pub struct HandleCache<H> {
    entries: HashMap<String, CacheEntry<H>>,
    idle_timeout: Duration,
    max_open: Option<usize>,
    pub total_opens: u64,
    pub total_reuses: u64,
    pub total_expired: u64,
    pub total_evicted: u64,
}

impl<H> HandleCache<H> {
    pub fn new(idle_timeout: Duration, max_open: Option<usize>) -> Self {
        Self {
            entries: HashMap::new(),
            idle_timeout,
            max_open: max_open.filter(|&m| m > 0),
            total_opens: 0,
            total_reuses: 0,
            total_expired: 0,
            total_evicted: 0,
        }
    }

    pub fn idle_timeout(&self) -> Duration {
        self.idle_timeout
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn contains(&self, key: &str) -> bool {
        self.entries.contains_key(key)
    }

    /// Returns the cached handle for `key` (marking it active and resetting its idle timer) or
    /// opens one with `open`. The boolean is true when an existing handle was reused.
    /// Every successful call must be paired with [`HandleCache::release`].
    pub fn acquire<E>(
        &mut self,
        key: &str,
        requested_path: &str,
        now: Instant,
        open: impl FnOnce() -> Result<H, E>,
    ) -> Result<(&mut CacheEntry<H>, bool), E> {
        if self.entries.contains_key(key) {
            self.total_reuses += 1;
            let e = self.entries.get_mut(key).expect("checked");
            e.active += 1;
            e.last_used = now;
            e.use_count += 1;
            return Ok((e, true));
        }
        if let Some(max) = self.max_open {
            while self.entries.len() >= max {
                if self.evict_lru_idle().is_none() {
                    break; // every handle is in use; exceed the soft limit rather than fail
                }
            }
        }
        let handle = open()?;
        self.total_opens += 1;
        let entry = CacheEntry {
            key: key.to_string(),
            requested_path: requested_path.to_string(),
            resolved_path: None,
            handle,
            opened_at: now,
            last_used: now,
            active: 1,
            use_count: 1,
        };
        self.entries.insert(key.to_string(), entry);
        Ok((self.entries.get_mut(key).expect("inserted"), false))
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut CacheEntry<H>> {
        self.entries.get_mut(key)
    }

    /// Ends an operation: decrements the active count and starts a fresh idle period.
    pub fn release(&mut self, key: &str, now: Instant) {
        if let Some(e) = self.entries.get_mut(key) {
            e.active = e.active.saturating_sub(1);
            e.last_used = now;
        }
    }

    fn evict_lru_idle(&mut self) -> Option<H> {
        let key = self
            .entries
            .values()
            .filter(|e| e.active == 0)
            .min_by_key(|e| e.last_used)
            .map(|e| e.key.clone())?;
        self.total_evicted += 1;
        self.entries.remove(&key).map(|e| e.handle)
    }

    /// Removes and returns idle handles whose idle period has elapsed.
    pub fn expire(&mut self, now: Instant) -> Vec<CacheEntry<H>> {
        let timeout = self.idle_timeout;
        let expired: Vec<String> = self
            .entries
            .values()
            .filter(|e| e.active == 0 && now.saturating_duration_since(e.last_used) >= timeout)
            .map(|e| e.key.clone())
            .collect();
        self.total_expired += expired.len() as u64;
        expired.iter().filter_map(|k| self.entries.remove(k)).collect()
    }

    /// The earliest instant at which an idle handle expires.
    pub fn next_deadline(&self) -> Option<Instant> {
        self.entries.values().filter(|e| e.active == 0).map(|e| e.last_used + self.idle_timeout).min()
    }

    /// Removes a handle explicitly. Returns `Err(())` when the handle is in use.
    pub fn remove(&mut self, key: &str) -> Result<Option<CacheEntry<H>>, ()> {
        match self.entries.get(key) {
            Some(e) if e.active > 0 => Err(()),
            Some(_) => Ok(self.entries.remove(key)),
            None => Ok(None),
        }
    }

    /// Removes every idle handle whose key satisfies `pred` (used before deleting/replacing a
    /// database file). Returns keys that could not be removed because they are in use.
    pub fn remove_matching(&mut self, pred: impl Fn(&CacheEntry<H>) -> bool) -> (Vec<CacheEntry<H>>, Vec<String>) {
        let keys: Vec<String> = self.entries.values().filter(|e| pred(e)).map(|e| e.key.clone()).collect();
        let mut removed = Vec::new();
        let mut busy = Vec::new();
        for k in keys {
            match self.remove(&k) {
                Ok(Some(e)) => removed.push(e),
                Ok(None) => {}
                Err(()) => busy.push(k),
            }
        }
        (removed, busy)
    }

    /// Removes every handle regardless of activity (shutdown).
    pub fn drain(&mut self) -> Vec<CacheEntry<H>> {
        self.entries.drain().map(|(_, e)| e).collect()
    }

    pub fn status(&self, now: Instant) -> Vec<CacheEntryStatus> {
        let mut v: Vec<CacheEntryStatus> = self
            .entries
            .values()
            .map(|e| {
                let idle = if e.active > 0 { Duration::ZERO } else { now.saturating_duration_since(e.last_used) };
                CacheEntryStatus {
                    key: e.key.clone(),
                    requested_path: e.requested_path.clone(),
                    resolved_path: e.resolved_path.clone(),
                    open: true,
                    active_operations: e.active,
                    use_count: e.use_count,
                    opened_seconds_ago: now.saturating_duration_since(e.opened_at).as_secs_f64(),
                    idle_seconds: idle.as_secs_f64(),
                    remaining_lifetime_seconds: (e.active == 0)
                        .then(|| self.idle_timeout.saturating_sub(idle).as_secs_f64()),
                }
            })
            .collect();
        v.sort_by(|a, b| a.key.cmp(&b.key));
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    /// A fake handle that records when it is closed.
    struct Fake {
        name: &'static str,
        closed: Rc<RefCell<Vec<&'static str>>>,
    }
    impl Drop for Fake {
        fn drop(&mut self) {
            self.closed.borrow_mut().push(self.name);
        }
    }

    fn open(name: &'static str, closed: &Rc<RefCell<Vec<&'static str>>>) -> impl FnOnce() -> Result<Fake, ()> {
        let closed = closed.clone();
        move || Ok(Fake { name, closed })
    }

    const MIN: Duration = Duration::from_secs(60);

    #[test]
    fn spec_example_timeline() {
        // 10:00 A opened; 10:01 B opened; 10:03 A reused; 10:06 B closes; 10:08 A closes.
        let closed = Rc::new(RefCell::new(Vec::new()));
        let mut c = HandleCache::new(DEFAULT_IDLE_TIMEOUT, None);
        let t0 = Instant::now();
        let (_, reused) = c.acquire("a", "a.nsf", t0, open("A", &closed)).unwrap();
        assert!(!reused);
        c.release("a", t0);
        c.acquire("b", "b.nsf", t0 + MIN, open("B", &closed)).unwrap();
        c.release("b", t0 + MIN);
        let (_, reused) = c.acquire("a", "a.nsf", t0 + 3 * MIN, open("A2", &closed)).unwrap();
        assert!(reused);
        c.release("a", t0 + 3 * MIN);

        drop(c.expire(t0 + 5 * MIN));
        assert!(closed.borrow().is_empty());
        assert_eq!(c.next_deadline(), Some(t0 + 6 * MIN));
        drop(c.expire(t0 + 6 * MIN));
        assert_eq!(*closed.borrow(), vec!["B"]);
        drop(c.expire(t0 + 7 * MIN));
        assert_eq!(*closed.borrow(), vec!["B"]);
        drop(c.expire(t0 + 8 * MIN));
        assert_eq!(*closed.borrow(), vec!["B", "A"]);
        assert!(c.is_empty());
        assert_eq!(c.next_deadline(), None);
    }

    #[test]
    fn active_handles_never_expire() {
        let closed = Rc::new(RefCell::new(Vec::new()));
        let mut c = HandleCache::new(DEFAULT_IDLE_TIMEOUT, None);
        let t0 = Instant::now();
        c.acquire("a", "a.nsf", t0, open("A", &closed)).unwrap();
        // Long-running operation: 20 minutes later still active.
        drop(c.expire(t0 + 20 * MIN));
        assert!(closed.borrow().is_empty());
        assert_eq!(c.next_deadline(), None);
        assert!(c.remove("a").is_err());
        // Completion starts a fresh five-minute idle period.
        c.release("a", t0 + 20 * MIN);
        drop(c.expire(t0 + 24 * MIN));
        assert!(closed.borrow().is_empty());
        drop(c.expire(t0 + 25 * MIN));
        assert_eq!(*closed.borrow(), vec!["A"]);
    }

    #[test]
    fn lru_eviction_when_full() {
        let closed = Rc::new(RefCell::new(Vec::new()));
        let mut c = HandleCache::new(DEFAULT_IDLE_TIMEOUT, Some(2));
        let t0 = Instant::now();
        c.acquire("a", "a", t0, open("A", &closed)).unwrap();
        c.release("a", t0);
        c.acquire("b", "b", t0 + MIN, open("B", &closed)).unwrap();
        c.release("b", t0 + MIN);
        c.acquire("c", "c", t0 + 2 * MIN, open("C", &closed)).unwrap();
        assert_eq!(*closed.borrow(), vec!["A"]);
        assert!(c.contains("b") && c.contains("c"));
    }

    #[test]
    fn eviction_skips_active_handles() {
        let closed = Rc::new(RefCell::new(Vec::new()));
        let mut c = HandleCache::new(DEFAULT_IDLE_TIMEOUT, Some(1));
        let t0 = Instant::now();
        c.acquire("a", "a", t0, open("A", &closed)).unwrap();
        c.acquire("b", "b", t0, open("B", &closed)).unwrap();
        assert!(closed.borrow().is_empty());
        assert_eq!(c.len(), 2);
    }

    #[test]
    fn status_reports_remaining_lifetime() {
        let closed = Rc::new(RefCell::new(Vec::new()));
        let mut c = HandleCache::new(DEFAULT_IDLE_TIMEOUT, None);
        let t0 = Instant::now();
        c.acquire("a", "a.nsf", t0, open("A", &closed)).unwrap();
        c.release("a", t0);
        let s = c.status(t0 + MIN);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].remaining_lifetime_seconds, Some(240.0));
        assert_eq!(s[0].idle_seconds, 60.0);
    }

    #[test]
    fn remove_matching_reports_busy() {
        let closed = Rc::new(RefCell::new(Vec::new()));
        let mut c = HandleCache::new(DEFAULT_IDLE_TIMEOUT, None);
        let t0 = Instant::now();
        c.acquire("x", "x", t0, open("X", &closed)).unwrap();
        let (removed, busy) = c.remove_matching(|e| e.key == "x");
        assert!(removed.is_empty());
        assert_eq!(busy, vec!["x".to_string()]);
    }
}
