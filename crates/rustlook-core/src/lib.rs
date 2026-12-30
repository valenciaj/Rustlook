// SPDX-License-Identifier: GPL-3.0-or-later
//! Domain models (mail, calendar, contacts, notes) shared by the UI, the API and the storage.

pub mod aliases;
pub mod attachment_reminder;
pub mod config;
pub mod contact_groups;
pub mod device_sync;
pub mod duplicates;
pub mod feeds;
pub mod invitation;
pub mod labels;
pub mod links;
pub mod mailto;
pub mod merge;
pub mod model;
pub mod notes;
pub mod notify;
pub mod phishing;
pub mod photo;
pub mod pim;
pub mod quote;
pub mod receipt;
pub mod reminder;
pub mod reply;
pub mod rich;
pub mod schedule;
pub mod snippets;
pub mod task_graph;
pub mod thread;
pub mod translate;
pub mod webhooks;

pub use aliases::*;
pub use contact_groups::*;
pub use duplicates::*;
pub use feeds::*;
pub use invitation::*;
pub use labels::*;
pub use merge::{ConflictField, ConflictPolicy, ItemKind, SyncConflict};
pub use model::*;
pub use notes::*;
pub use notify::*;
pub use phishing::*;
pub use pim::*;
pub use receipt::*;
pub use reminder::*;
use rustlook_i18n::trf;
pub use schedule::*;
pub use snippets::*;
pub use task_graph::{TaskGraph, TaskNode, TaskState};
pub use thread::Thread;
pub use webhooks::*;

/// Common core error.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{}", trf!("not found: {0}", .0))]
    NotFound(String),
    #[error("{}", trf!("invalid data: {0}", .0))]
    Invalid(String),
}

pub type Result<T> = std::result::Result<T, Error>;
