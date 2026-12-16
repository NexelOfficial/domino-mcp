//! Safe wrappers and high-level operations over the HCL Notes/Domino C API.
//!
//! All native work happens on the [`worker::Worker`] thread. Types that wrap native handles
//! are `!Send` and are only ever created inside worker jobs.

pub mod acl;
pub mod capabilities;
pub mod config;
pub mod database;
pub mod database_path;
pub mod design;
pub mod dxl;
pub mod error;
pub mod formula;
pub mod handle_cache;
pub mod identity;
pub mod idtable;
pub mod item;
pub mod lmbcs;
pub mod memory;
pub mod note;
pub mod ops;
pub mod runtime;
pub mod time;
pub mod util;
pub mod view;
pub mod worker;

pub use config::{Access, CoreConfig};
pub use error::{DominoError, ErrorCode, Result};
pub use worker::{Session, Worker};
