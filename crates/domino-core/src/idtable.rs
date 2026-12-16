//! RAII wrapper for native ID tables (idtable.h).

use domino_sys::DHANDLE;

use crate::error::{Result, check};
use crate::runtime::api;

pub struct IdTable {
    handle: DHANDLE,
}

impl IdTable {
    pub fn new() -> Result<Self> {
        let mut h: DHANDLE = 0;
        // SAFETY: valid output pointer; alignment 0 is the documented default.
        check(unsafe { api().IDCreateTable(0, &mut h) }, || "IDCreateTable".into())?;
        Ok(Self { handle: h })
    }

    /// Takes ownership of an ID table handle returned by the C API.
    ///
    /// # Safety
    /// `handle` must be a valid ID table owned by nobody else (or 0).
    pub unsafe fn from_raw(handle: DHANDLE) -> Option<Self> {
        if handle == 0 { None } else { Some(Self { handle }) }
    }

    pub fn handle(&self) -> DHANDLE {
        self.handle
    }

    pub fn len(&self) -> usize {
        // SAFETY: owned valid table.
        unsafe { api().IDEntries(self.handle) as usize }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn insert(&mut self, id: u32) -> Result<bool> {
        let mut inserted = 0;
        // SAFETY: owned valid table.
        check(unsafe { api().IDInsert(self.handle, id, &mut inserted) }, || "IDInsert".into())?;
        Ok(inserted != 0)
    }

    pub fn contains(&self, id: u32) -> bool {
        // SAFETY: owned valid table.
        unsafe { api().IDIsPresent(self.handle, id) != 0 }
    }

    /// Collects all IDs in ascending order.
    pub fn ids(&self) -> Vec<u32> {
        let mut out = Vec::with_capacity(self.len());
        let mut id = 0u32;
        let mut first = 1;
        // SAFETY: IDScan iterates a table we own; no modification during the scan.
        while unsafe { api().IDScan(self.handle, first, &mut id) } != 0 {
            out.push(id);
            first = 0;
        }
        out
    }
}

impl Drop for IdTable {
    fn drop(&mut self) {
        // SAFETY: owned valid table.
        unsafe { api().IDDestroyTable(self.handle) };
    }
}
