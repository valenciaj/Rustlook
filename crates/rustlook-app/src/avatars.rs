// SPDX-License-Identifier: GPL-3.0-or-later
//! Pictures of people, with their initials while there is none. They are read and drawn in the
//! background, so lists do not wait for them.

use crate::run_bg;
use adw::prelude::*;
use gtk::{gdk, gdk_pixbuf, glib};
use rustlook_core::{Address, MessageSummary, photo};
use rustlook_i18n::tr;
use rustlook_service::Service;
use rustlook_service::avatars::{Avatar, AvatarSource};
use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};
use std::sync::{Arc, LazyLock, Mutex};

/// In the message list.
const LIST_SIZE: i32 = 36;
const SENDER_SIZE: i32 = 48;
const RECIPIENT_SIZE: i32 = 28;
/// Recipients drawn in the reader; of the rest, only how many there are.
const MAX_RECIPIENTS: usize = 10;
/// Pixels per side kept: enough for the biggest one on a double density screen.
const PIXELS: i32 = 96;

/// A picture ready to be drawn: square, `PIXELS` per side.
struct Drawn {
    bytes: glib::Bytes,
    alpha: bool,
    stride: usize,
}

/// Pictures already decoded, by the hash of their file.
static DECODED: LazyLock<Mutex<HashMap<u64, Option<Arc<Drawn>>>>> = LazyLock::new(Mutex::default);
static HASHER: LazyLock<RandomState> = LazyLock::new(RandomState::new);

thread_local! {
    /// Last picture of the sender of each message: when the list is reloaded it is there from the
    /// start, without flashing the initials.
    static SENDERS: RefCell<HashMap<i64, (AvatarSource, gdk::Texture)>> = RefCell::default();
}

fn decode(data: &[u8]) -> Option<Arc<Drawn>> {
    let hash = HASHER.hash_one(data);
    let lock = || DECODED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(known) = lock().get(&hash) {
        return known.clone();
    }
    let drawn = scaled(data).map(Arc::new);
    let mut all = lock();
    if all.len() >= 300 {
        all.clear();
    }
    all.insert(hash, drawn.clone());
    drawn
}

/// Decodes the image and leaves the square in its middle.
fn scaled(data: &[u8]) -> Option<Drawn> {
    photo::media_type(data)?;
    let loader = gdk_pixbuf::PixbufLoader::new();
    loader.connect_size_prepared(|l, width, height| {
        let scale = f64::from(PIXELS) / f64::from(width.min(height).max(1));
        let side = |n: i32| ((f64::from(n) * scale).round() as i32).clamp(PIXELS, PIXELS * 50);
        l.set_size(side(width), side(height));
    });
    // It has to be closed even if it fails.
    let written = loader.write(data);
    loader.close().ok()?;
    written.ok()?;
    let image = loader.pixbuf()?;
    let image = image.apply_embedded_orientation().unwrap_or(image);
    let (left, top) = ((image.width() - PIXELS) / 2, (image.height() - PIXELS) / 2);
    if left < 0 || top < 0 {
        return None;
    }
    let square = image.new_subpixbuf(left, top, PIXELS, PIXELS).copy()?;
    Some(Drawn {
        bytes: square.read_pixel_bytes(),
        alpha: square.has_alpha(),
        stride: square.rowstride() as usize,
    })
}

fn texture(d: &Drawn) -> gdk::Texture {
    let format = if d.alpha { gdk::MemoryFormat::R8g8b8a8 } else { gdk::MemoryFormat::R8g8b8 };
    gdk::MemoryTexture::new(PIXELS, PIXELS, format, &d.bytes, d.stride).upcast()
}

/// Avatar with the initials of someone.
fn new(size: i32, name: &str) -> adw::Avatar {
    let avatar = adw::Avatar::new(size, Some(name), true);
    avatar.set_valign(gtk::Align::Center);
    avatar
}

fn name(a: &Address) -> &str {
    a.name.as_deref().unwrap_or(&a.email)
}

/// Says where the picture is from: the one in a message proves nothing about who sends it.
fn origin(source: AvatarSource) -> &'static str {
    match source {
        AvatarSource::Contact => tr("Picture from your contacts"),
        AvatarSource::Message => tr("Picture sent in the message, chosen by the sender"),
    }
}

/// Avatar of the sender for a row of the list. [`show_senders`] gives it its picture.
pub fn sender(m: &MessageSummary) -> adw::Avatar {
    let avatar = new(LIST_SIZE, m.from.as_ref().map(name).unwrap_or_default());
    SENDERS.with_borrow(|s| set(&avatar, "", s.get(&m.id)));
    avatar
}

/// `about` goes in the tooltip before where the picture is from.
fn set(avatar: &adw::Avatar, about: &str, picture: Option<&(AvatarSource, gdk::Texture)>) {
    avatar.set_custom_image(picture.map(|(_, t)| t));
    let lines = [about, picture.map(|(s, _)| origin(*s)).unwrap_or_default()];
    let lines: Vec<&str> = lines.into_iter().filter(|l| !l.is_empty()).collect();
    avatar.set_tooltip_text((!lines.is_empty()).then(|| lines.join("\n")).as_deref());
}

/// Puts their pictures to the rows of the list: message and avatar.
pub fn show_senders(service: &Arc<Service>, rows: Vec<(i64, adw::Avatar)>) {
    if rows.is_empty() {
        return;
    }
    let svc = service.clone();
    let ids: Vec<i64> = rows.iter().map(|(id, _)| *id).collect();
    glib::spawn_future_local(async move {
        let found = background(move || svc.sender_avatars(&ids)).await;
        SENDERS.with_borrow_mut(|s| {
            if s.len() > 2000 {
                s.clear();
            }
            for (id, avatar) in rows {
                match found.get(&id) {
                    Some(p) => s.insert(id, p.clone()),
                    None => s.remove(&id),
                };
                set(&avatar, "", s.get(&id));
            }
        });
    });
}

/// Finds the pictures and decodes them away from the interface.
async fn background<K: std::hash::Hash + Eq + Send + 'static>(
    find: impl FnOnce() -> rustlook_service::Result<HashMap<K, Avatar>> + Send + 'static,
) -> HashMap<K, (AvatarSource, gdk::Texture)> {
    let found: Vec<(K, AvatarSource, Arc<Drawn>)> = run_bg(async move {
        let found = find().unwrap_or_else(|e| {
            tracing::warn!(error = %e, "could not read the pictures of people");
            HashMap::new()
        });
        found.into_iter().filter_map(|(k, a)| Some((k, a.source, decode(&a.data)?))).collect()
    })
    .await;
    found.into_iter().map(|(k, source, d)| (k, (source, texture(&d)))).collect()
}

/// Header of the open message: `text` with the sender on its left and the recipients below.
pub fn header(
    service: &Arc<Service>,
    m: &MessageSummary,
    text: &impl IsA<gtk::Widget>,
) -> gtk::Widget {
    if !service.settings().view.avatars {
        return text.clone().upcast();
    }
    let mut people: Vec<(&Address, adw::Avatar)> = Vec::new();
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    if let Some(from) = &m.from {
        let avatar = new(SENDER_SIZE, name(from));
        avatar.set_valign(gtk::Align::Start);
        line.append(&avatar);
        people.push((from, avatar));
    }
    let column = gtk::Box::new(gtk::Orientation::Vertical, 6);
    column.set_hexpand(true);
    column.append(text);
    let recipients: Vec<&Address> = m.to.iter().chain(&m.cc).collect();
    if !recipients.is_empty() {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        for r in recipients.iter().take(MAX_RECIPIENTS) {
            let avatar = new(RECIPIENT_SIZE, name(r));
            row.append(&avatar);
            people.push((r, avatar));
        }
        if let Some(rest) = recipients.get(MAX_RECIPIENTS..).filter(|r| !r.is_empty()) {
            let who: Vec<String> = rest.iter().take(50).map(|a| a.to_string()).collect();
            row.append(
                &gtk::Label::builder()
                    .label(format!("+{}", rest.len()))
                    .tooltip_text(who.join("\n"))
                    .css_classes(["dim-label", "caption"])
                    .build(),
            );
        }
        column.append(&row);
    }
    line.append(&column);

    let people: Vec<(String, String, adw::Avatar)> = people
        .into_iter()
        .map(|(a, avatar)| {
            set(&avatar, &a.to_string(), None);
            (a.email.trim().to_lowercase(), a.to_string(), avatar)
        })
        .collect();
    let (svc, id) = (service.clone(), m.id);
    glib::spawn_future_local(async move {
        let found = background(move || svc.message_avatars(id)).await;
        for (email, about, avatar) in people {
            set(&avatar, &about, found.get(&email));
        }
    });
    line.upcast()
}

/// Puts their pictures to the contacts of a list.
pub fn show_contacts(service: &Arc<Service>, rows: Vec<(i64, adw::Avatar)>) {
    let svc = service.clone();
    let ids: Vec<i64> = rows.iter().map(|(id, _)| *id).collect();
    glib::spawn_future_local(async move {
        let found = background(move || {
            let mut found = HashMap::new();
            for id in ids {
                if let Some(data) = svc.store().contact_photo(id)? {
                    let avatar = Avatar { source: AvatarSource::Contact, data: Arc::new(data) };
                    found.insert(id, avatar);
                }
            }
            Ok(found)
        })
        .await;
        for (id, avatar) in rows {
            avatar.set_custom_image(found.get(&id).map(|(_, t)| t));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_are_cropped_to_a_square() {
        let pixbuf =
            gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, false, 8, 300, 40).unwrap();
        pixbuf.fill(0x3584e4ff);
        for kind in ["png", "jpeg"] {
            let d = scaled(&pixbuf.save_to_bufferv(kind, &[]).unwrap()).unwrap();
            assert!(d.bytes.len() >= d.stride * (PIXELS as usize - 1));
            assert!((0x30..0x3a).contains(&d.bytes[0]), "{kind}: {}", d.bytes[0]);
        }
        assert!(scaled(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x30\0\0\0\x30").is_none());
        assert!(decode(b"hola").is_none());
    }
}
