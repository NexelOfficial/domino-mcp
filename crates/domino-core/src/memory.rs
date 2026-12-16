//! RAII wrappers for native memory handles.
//!
//! The C API has two families: `DHANDLE` blocks (`OSMemAlloc`/`OSLockObject`/`OSUnlockObject`/
//! `OSMemFree`) and `MEMHANDLE` blocks (`OSMemoryAllocate`/`OSMemoryLock`/`OSMemoryUnlock`/
//! `OSMemoryFree`). Each function documents which family its returned handle belongs to.

use domino_sys::{DHANDLE, MEMHANDLE};

use crate::error::{DominoError, Result, check};
use crate::runtime::api;

/// An owned `DHANDLE` memory block, freed with `OSMemFree`.
pub struct DBlock {
    handle: DHANDLE,
}

impl DBlock {
    /// Takes ownership of a handle returned by a C API function documented to require `OSMemFree`.
    ///
    /// # Safety
    /// `handle` must be a valid, otherwise unowned DHANDLE memory block (or 0).
    pub unsafe fn from_raw(handle: DHANDLE) -> Option<Self> {
        if handle == 0 { None } else { Some(Self { handle }) }
    }

    pub fn handle(&self) -> DHANDLE {
        self.handle
    }

    pub fn size(&self) -> Result<usize> {
        let mut size = 0u32;
        // SAFETY: valid handle owned by self.
        check(unsafe { api().OSMemGetSize(self.handle, &mut size) }, || "OSMemGetSize".into())?;
        Ok(size as usize)
    }

    /// Locks the block and passes its bytes (`len` bytes from the start) to `f`.
    pub fn with_bytes<R>(&self, len: usize, f: impl FnOnce(&[u8]) -> R) -> R {
        let _lock = DBlockLock::new(self.handle);
        // SAFETY: the block is locked for the guard's lifetime and at least `len` bytes long
        // (callers pass sizes reported by the API that produced the block).
        let slice = unsafe { std::slice::from_raw_parts(_lock.ptr as *const u8, len) };
        f(slice)
    }

    /// Locks the block, returning a guard exposing the raw pointer.
    pub fn lock(&self) -> DBlockLock {
        DBlockLock::new(self.handle)
    }

    /// Releases ownership without freeing.
    pub fn into_raw(self) -> DHANDLE {
        let h = self.handle;
        std::mem::forget(self);
        h
    }
}

impl Drop for DBlock {
    fn drop(&mut self) {
        // SAFETY: owned, valid handle.
        unsafe { api().OSMemFree(self.handle) };
    }
}

/// Lock guard for a DHANDLE block (`OSLockObject` / `OSUnlockObject`).
pub struct DBlockLock {
    handle: DHANDLE,
    pub ptr: *mut std::ffi::c_void,
}

impl DBlockLock {
    pub fn new(handle: DHANDLE) -> Self {
        // SAFETY: caller provides a valid handle.
        let ptr = unsafe { api().OSLockObject(handle) };
        Self { handle, ptr }
    }
}

impl Drop for DBlockLock {
    fn drop(&mut self) {
        // SAFETY: matches the OSLockObject in new().
        unsafe { api().OSUnlockObject(self.handle) };
    }
}

/// An owned `MEMHANDLE` block, freed with `OSMemoryFree`.
pub struct MemBlock {
    handle: MEMHANDLE,
}

impl MemBlock {
    /// # Safety
    /// `handle` must be a valid, otherwise unowned MEMHANDLE (or 0).
    pub unsafe fn from_raw(handle: MEMHANDLE) -> Option<Self> {
        if handle == 0 { None } else { Some(Self { handle }) }
    }

    pub fn allocate(size: usize) -> Result<Self> {
        let mut h: MEMHANDLE = 0;
        let size = u32::try_from(size).map_err(|_| DominoError::invalid("allocation too large"))?;
        // SAFETY: output pointer valid. Type 0 is used by the official samples for general memory.
        check(unsafe { api().OSMemoryAllocate(0, size, &mut h) }, || "OSMemoryAllocate".into())?;
        Ok(Self { handle: h })
    }

    pub fn handle(&self) -> MEMHANDLE {
        self.handle
    }

    pub fn size(&self) -> usize {
        // SAFETY: owned valid handle.
        unsafe { api().OSMemoryGetSize(self.handle) as usize }
    }

    /// Copies the whole block.
    pub fn to_vec(&self) -> Vec<u8> {
        let size = self.size();
        if size == 0 {
            return Vec::new();
        }
        // SAFETY: locked for the duration of the copy; size reported by the runtime.
        unsafe {
            let p = api().OSMemoryLock(self.handle) as *const u8;
            if p.is_null() {
                return Vec::new();
            }
            let v = std::slice::from_raw_parts(p, size).to_vec();
            api().OSMemoryUnlock(self.handle);
            v
        }
    }

    /// Interprets the block as NUL-terminated LMBCS text.
    pub fn to_string_lossy(&self) -> String {
        crate::lmbcs::from_lmbcs_z(&self.to_vec())
    }

    pub fn into_raw(self) -> MEMHANDLE {
        let h = self.handle;
        std::mem::forget(self);
        h
    }
}

impl Drop for MemBlock {
    fn drop(&mut self) {
        // SAFETY: owned valid handle.
        unsafe { api().OSMemoryFree(self.handle) };
    }
}
