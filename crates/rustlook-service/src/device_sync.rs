// SPDX-License-Identifier: GPL-3.0-or-later
//! Same settings, rules, templates... on all the user's devices, without a server of ours.
//!
//! Each device leaves one encrypted file per part (`mail`, `calendar`...) with everything it
//! knows, and reads those of the others. See `docs/DEVICE_SYNC.md`.

use crate::device_place::{ENDING, Place, Remote};
use crate::storage_move::sha256;
use crate::{Error, Result, Service};
use chrono::{DateTime, Utc};
use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use rustlook_core::config::{Config, DeviceSyncConfig};
use rustlook_core::device_sync::{apply_settings, settings_by_path};
use rustlook_crypto::sealed::SealKey;
use rustlook_i18n::tr;
use rustlook_secrets::SecretKind;
use rustlook_store::device_sync::{
    CALENDAR, CONTACTS, JUNK, MAIL, NEWS, NOTES, PHOTOS, Records, SETTINGS, SyncFile, SyncPart,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{Read, Write};

/// Format of the files. One with a higher number is left for whoever understands it.
const FORMAT: u32 = 1;

/// Letters and digits of the code, without those that look alike (I, L, O, U).
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
/// The code holds a 128-bit key and, to notice typing errors, the start of its hash.
const KEY_BYTES: usize = 16;
const CODE_BYTES: usize = 20;

/// What a sync did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct DeviceSyncReport {
    /// Settings and items changed here by what came from other devices.
    pub changed: usize,
    /// Files sent because something had changed here.
    pub sent: usize,
    /// Some device has a newer version, whose files cannot be read here.
    pub needs_update: bool,
}

/// A device that syncs with this one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SyncedDevice {
    pub id: String,
    pub name: String,
    /// Last time it sent something.
    pub last_change: DateTime<Utc>,
    pub this_device: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct DeviceSyncStatus {
    pub enabled: bool,
    pub last_sync: Option<DateTime<Utc>>,
    pub devices: Vec<SyncedDevice>,
}

/// How to begin syncing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Start {
    /// The first device. If the place already has files of others, it fails with
    /// [`Error::SyncInUse`] unless `replace`, which deletes them.
    First { replace: bool },
    /// With the code of another device.
    Join(String),
}

#[derive(Serialize, Deserialize)]
struct Content {
    device_name: String,
    saved_at: DateTime<Utc>,
    mark: String,
    records: Records,
}

fn code_from(key: &[u8]) -> String {
    let hash = sha256(key);
    let check = (0..CODE_BYTES - KEY_BYTES)
        .map(|i| u8::from_str_radix(&hash[2 * i..2 * i + 2], 16).unwrap_or_default());
    let bytes: Vec<u8> = key.iter().copied().chain(check).collect();
    let bit = |i: usize| usize::from(bytes[i / 8] >> (7 - i % 8) & 1);
    let letters: Vec<char> = (0..CODE_BYTES * 8 / 5)
        .map(|n| ALPHABET[(0..5).fold(0, |v, i| v << 1 | bit(n * 5 + i))] as char)
        .collect();
    letters.chunks(4).map(String::from_iter).collect::<Vec<_>>().join("-")
}

/// The code as it is stored, however it was typed; `None` if it has an error.
pub fn parse_code(text: &str) -> Option<String> {
    let mut bits = Vec::new();
    for c in text.chars().filter(|c| c.is_alphanumeric()) {
        let c = match c.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            c => c,
        };
        let n = ALPHABET.iter().position(|a| *a as char == c)?;
        bits.extend((0..5).rev().map(|i| (n >> i & 1) as u8));
    }
    if bits.len() != CODE_BYTES * 8 {
        return None;
    }
    let bytes: Vec<u8> = bits.chunks(8).map(|b| b.iter().fold(0, |v, b| v << 1 | b)).collect();
    let code = code_from(&bytes[..KEY_BYTES]);
    let same = code
        .bytes()
        .filter(|b| *b != b'-')
        .eq(bits.chunks(5).map(|b| ALPHABET[b.iter().fold(0, |v, b| v << 1 | usize::from(*b))]));
    same.then_some(code)
}

fn random_hex(len: usize) -> Result<String> {
    let mut text = rustlook_secrets::generate_key()?;
    text.truncate(len);
    Ok(text)
}

fn new_code() -> Result<String> {
    let hex = random_hex(KEY_BYTES * 2)?;
    let byte = |i: usize| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap_or_default();
    Ok(code_from(&(0..KEY_BYTES).map(byte).collect::<Vec<_>>()))
}

/// Names and content of the files of the devices that share a code.
struct Group {
    key: SealKey,
    /// Start of the names: it says nothing about the code, but tells its files from others.
    prefix: String,
}

impl Group {
    fn new(code: &str) -> Result<Self> {
        let key = SealKey::new(code.as_bytes())?;
        let prefix = key.name(b"device sync")?[..16].to_string();
        Ok(Self { key, prefix })
    }

    fn name(&self, device: &str, part: &str) -> String {
        format!("{}.{device}.{part}{ENDING}", self.prefix)
    }

    /// Device and part of a file of the group.
    fn parse<'a>(&self, name: &'a str) -> Option<(&'a str, &'a str)> {
        let rest = name.strip_prefix(&self.prefix)?.strip_prefix('.')?;
        rest.strip_suffix(ENDING)?.split_once('.')
    }

    fn seal(&self, name: &str, content: &Content) -> Result<Vec<u8>> {
        let json = serde_json::to_vec(content).map_err(std::io::Error::from)?;
        let mut z = DeflateEncoder::new(Vec::new(), Compression::default());
        z.write_all(&FORMAT.to_be_bytes())?;
        z.write_all(&json)?;
        Ok(self.key.seal(name, &z.finish()?)?)
    }

    /// `None` if a newer version wrote it.
    fn open(&self, name: &str, data: &[u8]) -> Result<Option<Content>> {
        let packed = self.key.open(name, data)?;
        let mut plain = Vec::new();
        DeflateDecoder::new(packed.as_slice()).read_to_end(&mut plain)?;
        let damaged = || Error::Action(tr("a synced file is damaged").into());
        let (format, json) = plain.split_first_chunk().ok_or_else(damaged)?;
        if u32::from_be_bytes(*format) > FORMAT {
            return Ok(None);
        }
        Ok(Some(serde_json::from_slice(json).map_err(|_| damaged())?))
    }
}

fn parts(c: &DeviceSyncConfig) -> Vec<&'static str> {
    let all = [
        (c.settings, SETTINGS),
        (c.mail, MAIL),
        (c.calendar, CALENDAR),
        (c.contacts, CONTACTS),
        (c.contacts, PHOTOS),
        (c.notes, NOTES),
        (c.news, NEWS),
        (c.junk, JUNK),
    ];
    all.into_iter().filter(|(on, _)| *on).map(|(_, p)| p).collect()
}

fn not_set_up() -> Error {
    Error::Action(tr("the devices are not set up to sync (Preferences → Devices)").into())
}

impl Service {
    /// Begins to sync with the place in `c`. Returns the code for the other devices.
    pub async fn start_device_sync(&self, c: &DeviceSyncConfig, start: Start) -> Result<String> {
        let _guard = self.device_sync.lock().await;
        let code = match &start {
            Start::First { .. } => new_code()?,
            Start::Join(text) => parse_code(text)
                .ok_or_else(|| Error::Action(tr("the code is not right: check it").into()))?,
        };
        let group = Group::new(&code)?;
        let mut place = self.open_place(c).await?;
        let files = place.list().await?;
        match start {
            Start::First { replace: false } if !files.is_empty() => {
                place.close().await;
                return Err(Error::SyncInUse);
            }
            Start::First { .. } => {
                for f in &files {
                    place.delete(&f.name).await?;
                }
            }
            Start::Join(_) if !files.iter().any(|f| group.parse(&f.name).is_some()) => {
                place.close().await;
                let text = tr("no device has left anything there with this code");
                return Err(Error::Action(text.into()));
            }
            Start::Join(_) => {}
        }
        place.close().await;
        let label = tr("Rustlook: code to sync the devices");
        self.secrets.set(&SecretKind::DeviceSyncCode, label, &code).await?;
        {
            let store = self.store();
            store.sync_reset()?;
            store.set_sync_device(&random_hex(8)?)?;
        }
        let new = DeviceSyncConfig { enabled: true, ..c.clone() };
        self.change_settings(|c| Ok(Config { device_sync: new.clone(), ..c.clone() }))?;
        Ok(code)
    }

    /// Stops syncing. What is on this device stays. Deletes its files from the place, or those of
    /// every device if `all`; `false` if they could not be deleted.
    pub async fn stop_device_sync(&self, all: bool) -> Result<bool> {
        let _guard = self.device_sync.lock().await;
        let c = self.settings().device_sync;
        let me = self.store().sync_device()?.map(|(id, _)| id);
        let clean = async {
            let group = self.sync_group().await?;
            let mut place = self.open_place(&c).await?;
            for f in place.list().await? {
                let device = group.parse(&f.name).map(|(d, _)| d);
                if device.is_some() && (all || device == me.as_deref()) {
                    place.delete(&f.name).await?;
                }
            }
            place.close().await;
            Ok::<_, Error>(())
        };
        let cleaned = clean.await.inspect_err(|e| {
            tracing::warn!(error = %e, "the files of this device could not be deleted");
        });
        self.change_settings(|c| {
            let mut c = c.clone();
            c.device_sync.enabled = false;
            Ok(c)
        })?;
        self.store().sync_reset()?;
        self.secrets.delete(&SecretKind::DeviceSyncCode).await?;
        Ok(cleaned.is_ok())
    }

    /// Deletes the files of a device that is no longer used. If it is, it leaves them again.
    pub async fn forget_device(&self, id: &str) -> Result<()> {
        // First, whatever only that device knows.
        self.sync_devices().await?;
        let _guard = self.device_sync.lock().await;
        let group = self.sync_group().await?;
        let mut place = self.open_place(&self.settings().device_sync).await?;
        for f in place.list().await? {
            if group.parse(&f.name).is_some_and(|(d, _)| d == id) {
                place.delete(&f.name).await?;
            }
        }
        let left = place.list().await?;
        place.close().await;
        self.store().keep_sync_files(&left.iter().map(|f| f.name.as_str()).collect::<Vec<_>>())?;
        Ok(())
    }

    /// Code to join from another device, if this one syncs.
    pub async fn device_sync_code(&self) -> Result<Option<String>> {
        Ok(self.secrets.get(&SecretKind::DeviceSyncCode).await?)
    }

    async fn sync_group(&self) -> Result<Group> {
        Group::new(&self.device_sync_code().await?.ok_or_else(not_set_up)?)
    }

    pub fn device_sync_status(&self) -> Result<DeviceSyncStatus> {
        let enabled = self.settings().device_sync.enabled;
        let store = self.store();
        let Some((me, last_sync)) = store.sync_device()?.filter(|_| enabled) else {
            return Ok(DeviceSyncStatus::default());
        };
        let mut devices: BTreeMap<String, SyncedDevice> = BTreeMap::new();
        for f in store.sync_files()? {
            let new = SyncedDevice {
                this_device: f.device == me,
                id: f.device.clone(),
                name: f.device_name,
                last_change: f.saved_at,
            };
            let d = devices.entry(f.device).or_insert_with(|| new.clone());
            if new.last_change > d.last_change {
                *d = new;
            }
        }
        let mut devices: Vec<_> = devices.into_values().collect();
        devices.sort_by_key(|d| (!d.this_device, d.name.to_lowercase()));
        Ok(DeviceSyncStatus { enabled, last_sync, devices })
    }

    /// Whether something has changed here since the last sync. It does not use the network.
    pub fn device_changes_pending(&self) -> Result<bool> {
        let c = self.settings();
        let mut store = self.store();
        let Some((me, _)) = store.sync_device()?.filter(|_| c.device_sync.enabled) else {
            return Ok(false);
        };
        let parts = parts(&c.device_sync);
        store.sync_capture(
            &me,
            Utc::now(),
            &parts,
            |_| None,
            &settings_by_path(&c),
            &defaults(),
        )?;
        for part in parts {
            let hash = content_hash(&store.sync_records(part)?, &c.device_sync.device_name)?;
            if store.sync_part(part)?.hash != Some(hash) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Reads what the other devices have changed and sends what has changed here.
    pub async fn sync_devices(&self) -> Result<DeviceSyncReport> {
        let _guard = self.device_sync.lock().await;
        let c = self.settings().device_sync;
        if !c.enabled {
            return Err(not_set_up());
        }
        let group = self.sync_group().await?;
        let mut place = self.open_place(&c).await?;
        let report = self.sync_devices_in(&mut place, &group, &c).await;
        place.close().await;
        report
    }

    async fn sync_devices_in(
        &self,
        place: &mut Place,
        group: &Group,
        c: &DeviceSyncConfig,
    ) -> Result<DeviceSyncReport> {
        let mut report = DeviceSyncReport::default();
        let parts = parts(c);
        let files: Vec<Remote> =
            place.list().await?.into_iter().filter(|f| group.parse(&f.name).is_some()).collect();
        let me = self.own_device(place, group, &files).await?;

        let known: BTreeMap<String, String> =
            self.store().sync_files()?.into_iter().map(|f| (f.name, f.version)).collect();
        let mut arrived = Vec::new();
        for f in &files {
            let Some((device, part)) = group.parse(&f.name) else { continue };
            if device == me || !parts.contains(&part) || known.get(&f.name) == Some(&f.version) {
                continue;
            }
            let Some(data) = place.get(&f.name).await? else { continue };
            match group.open(&f.name, &data) {
                Ok(Some(content)) => arrived.push((f, device, part, content)),
                Ok(None) => report.needs_update = true,
                // It may be half copied by another program: next time.
                Err(e) => tracing::warn!(error = %e, file = f.name, "could not read a synced file"),
            }
        }

        let now = Utc::now();
        let applied = {
            let settings = settings_by_path(&self.settings());
            // Not released until the end, so that nothing changes in between.
            let mut store = self.store();
            let others = |part: &str| {
                let theirs =
                    |f: &Remote| group.parse(&f.name).is_some_and(|(d, p)| d != me && p == part);
                Some(files.iter().any(theirs))
            };
            store.sync_capture(&me, now, &parts, others, &settings, &defaults())?;
            for (_, _, part, content) in &arrived {
                store.sync_merge(part, &content.records, now)?;
            }
            let applied = store.sync_apply(&me, now, &parts)?;
            for (f, device, _, content) in &arrived {
                store.set_sync_file(&SyncFile {
                    name: f.name.clone(),
                    version: f.version.clone(),
                    device: device.to_string(),
                    device_name: content.device_name.clone(),
                    saved_at: content.saved_at,
                })?;
            }
            applied
        };
        report.changed = applied.changed;
        if !applied.settings.is_empty() {
            let before = self.settings();
            if apply_settings(&before, &applied.settings).clamped() != before {
                self.change_settings(|c| Ok(apply_settings(c, &applied.settings)))?;
            }
            let settings = settings_by_path(&self.settings());
            report.changed += self.store().sync_settings_applied(&applied.settings, &settings)?;
        }

        for part in &parts {
            let name = group.name(&me, part);
            let (records, sent) = {
                let store = self.store();
                (store.sync_records(part)?, store.sync_part(part)?)
            };
            let hash = content_hash(&records, &c.device_name)?;
            let there = files.iter().any(|f| f.name == name);
            if there && sent.hash.as_ref() == Some(&hash) {
                continue;
            }
            // Noted down before sending: if it is cut off, the file is still known as ours.
            let mark = random_hex(16)?;
            let mut sent = SyncPart { hash: None, mark: Some(mark.clone()) };
            self.store().set_sync_part(part, &sent)?;
            let content =
                Content { device_name: c.device_name.clone(), saved_at: now, mark, records };
            place.put(&name, group.seal(&name, &content)?).await?;
            sent.hash = Some(hash);
            self.store().set_sync_part(part, &sent)?;
            report.sent += 1;
        }
        let files = if report.sent > 0 { place.list().await? } else { files };
        let store = self.store();
        if report.sent > 0 {
            for f in &files {
                if let Some((device, _)) = group.parse(&f.name).filter(|(d, _)| *d == me) {
                    store.set_sync_file(&SyncFile {
                        name: f.name.clone(),
                        version: f.version.clone(),
                        device: device.to_string(),
                        device_name: c.device_name.clone(),
                        saved_at: now,
                    })?;
                }
            }
        }
        store.keep_sync_files(&files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>())?;
        store.set_last_device_sync(Utc::now())?;
        Ok(report)
    }

    /// Id of this device. If its files were written by another one (its disk was copied, or an old
    /// backup was restored), it takes a new one, so as not to overwrite each other.
    async fn own_device(
        &self,
        place: &mut Place,
        group: &Group,
        files: &[Remote],
    ) -> Result<String> {
        let (me, known) = {
            let store = self.store();
            let (me, _) = store.sync_device()?.ok_or_else(not_set_up)?;
            (me, store.sync_files()?)
        };
        for f in files {
            let Some((_, part)) = group.parse(&f.name).filter(|(d, _)| *d == me) else { continue };
            if known.iter().any(|k| k.name == f.name && k.version == f.version) {
                continue;
            }
            let mark = self.store().sync_part(part)?.mark;
            let Some(data) = place.get(&f.name).await? else { continue };
            let ours = match group.open(&f.name, &data) {
                Ok(Some(content)) => Some(content.mark) == mark,
                _ => false,
            };
            if !ours {
                let new = random_hex(8)?;
                tracing::warn!("another device had the id of this one: it takes a new one");
                self.store().set_sync_device(&new)?;
                return Ok(new);
            }
        }
        Ok(me)
    }
}

fn defaults() -> BTreeMap<String, serde_json::Value> {
    settings_by_path(&Config::default())
}

fn content_hash(records: &Records, device_name: &str) -> Result<String> {
    let json = serde_json::to_vec(&(device_name, records)).map_err(std::io::Error::from)?;
    Ok(sha256(&json))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_survive_being_typed() {
        let code = new_code().unwrap();
        assert_eq!((code.len(), code.split('-').count()), (39, 8));
        assert_ne!(code, new_code().unwrap());
        assert_eq!(parse_code(&code), Some(code.clone()));
        let typed = format!(" {} ", code.to_lowercase().replace('-', " "));
        assert_eq!(parse_code(&typed.replace('0', "o").replace('1', "l")), Some(code.clone()));
        // Any wrong letter is noticed.
        let mut wrong = code.clone().into_bytes();
        wrong[0] = if wrong[0] == b'A' { b'B' } else { b'A' };
        assert_eq!(parse_code(std::str::from_utf8(&wrong).unwrap()), None);
        assert_eq!(parse_code(&code[..20]), None);
        assert_eq!(parse_code(""), None);
    }

    #[test]
    fn files_only_open_with_the_code() {
        let (a, b) = (Group::new(&new_code().unwrap()).unwrap(), Group::new("other").unwrap());
        let name = a.name("d1", MAIL);
        assert_eq!((a.parse(&name), b.parse(&name)), (Some(("d1", MAIL)), None));
        let content = Content {
            device_name: "Portátil".into(),
            saved_at: Utc::now(),
            mark: "m".into(),
            records: Records::new(),
        };
        let data = a.seal(&name, &content).unwrap();
        assert_eq!(a.open(&name, &data).unwrap().unwrap().device_name, "Portátil");
        assert!(b.open(&name, &data).is_err());
        assert!(a.open(&a.name("d2", MAIL), &data).is_err());
    }
}
