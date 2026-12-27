// SPDX-License-Identifier: GPL-3.0-or-later
//! CalDAV (RFC 4791) and CardDAV (RFC 6352) for Rustlook.

pub mod client;
pub mod ical;
pub mod itip;
mod text;
pub mod update;
pub mod vcard;

pub use client::{Auth, Changes, Client, Collection, Error, Kind, Resource, Result};
pub use text::decode;
