// SPDX-License-Identifier: GPL-3.0-or-later
//! CalDAV (RFC 4791) y CardDAV (RFC 6352) para Rustlook.

pub mod client;
pub mod ical;
mod text;
pub mod vcard;

pub use client::{Auth, Client, Collection, Error, Kind, Resource, Result};
