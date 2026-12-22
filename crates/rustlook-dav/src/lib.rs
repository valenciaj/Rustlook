// SPDX-License-Identifier: GPL-3.0-or-later
//! CalDAV (RFC 4791) and CardDAV (RFC 6352) for Rustlook.

pub mod client;
pub mod ical;
mod text;
pub mod vcard;

pub use client::{Auth, Client, Collection, Error, Kind, Resource, Result};
