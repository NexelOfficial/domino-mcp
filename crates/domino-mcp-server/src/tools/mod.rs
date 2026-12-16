//! Tool registrations, grouped by area. Descriptions are written for AI clients: what the tool
//! does, its important side effects, and its limitations.

mod agent;
mod analysis;
mod application;
mod database;
mod design;
mod document;
mod project;
mod runtime;
mod search;
mod source;
mod srcctl;
mod structure;
mod view;

use crate::registry::Registry;

pub fn register_all(r: &mut Registry) {
    runtime::register(r);
    database::register(r);
    database::register_admin(r);
    document::register(r);
    design::register(r);
    search::register(r);
    source::register(r);
    analysis::register(r);
    application::register(r);
    srcctl::register(r);
    project::register(r);
    agent::register(r);
    structure::register(r);
    view::register(r);
}
