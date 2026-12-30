// SPDX-License-Identifier: GPL-3.0-or-later
//! Conversations: grouping of the list and the strip of thread messages in the reader.

use adw::prelude::*;
use rustlook_core::{FolderRole, MessageSummary, Thread};
use rustlook_i18n::{tr, trc, trf};
use rustlook_service::Service;
use std::collections::HashSet;
use std::rc::Rc;

/// Groups the list according to the preferences. Without threads, each message is a thread of one.
pub fn group(service: &Service, list: Vec<MessageSummary>) -> Vec<Thread> {
    let t = service.settings().threads;
    if t.enabled {
        return rustlook_core::thread::group(list, t.by_subject);
    }
    group_none(list)
}

/// One thread per message, in the same order.
pub fn group_none(list: Vec<MessageSummary>) -> Vec<Thread> {
    list.into_iter()
        .map(|m| Thread {
            subject: m.subject.clone(),
            unread: usize::from(!m.flags.seen),
            messages: vec![m],
        })
        .collect()
}

/// Identifies the thread between reloads: the Message-ID of its first message.
pub fn key(t: &Thread) -> String {
    let first = &t.messages[0];
    first.message_id.clone().unwrap_or_else(|| format!("#{}", first.id))
}

/// Which threads are expanded in the list. It survives reloads, e.g. after a sync.
#[derive(Default)]
pub struct Expansion {
    /// The setting: threads start expanded.
    default: bool,
    /// Threads (by [`key`]) that the user left the other way.
    changed: std::collections::HashSet<String>,
}

impl Expansion {
    /// Changing the setting applies to every thread, including those opened or closed by hand.
    pub fn set_default(&mut self, expanded: bool) {
        if self.default != expanded {
            self.default = expanded;
            self.changed.clear();
        }
    }

    pub fn is_open(&self, key: &str) -> bool {
        self.default != self.changed.contains(key)
    }

    pub fn set_open(&mut self, key: String, open: bool) {
        if open == self.default {
            self.changed.remove(&key);
        } else {
            self.changed.insert(key);
        }
    }
}

/// Message opened when clicking a thread: the first unread one or, if there is none, the last.
pub fn to_open(t: &Thread) -> MessageSummary {
    t.messages.iter().find(|m| !m.flags.seen).unwrap_or_else(|| t.latest()).clone()
}

/// What the list row shows: the last message, in bold if anything in the thread is unread.
pub fn row_summary(t: &Thread) -> MessageSummary {
    let mut m = t.latest().clone();
    m.flags.seen = t.unread == 0;
    if t.len() > 1 && !t.subject.is_empty() {
        m.subject = t.subject.clone();
    }
    m.returned_at = t.messages.iter().filter_map(|m| m.returned_at).max();
    m.has_attachments = t.messages.iter().any(|m| m.has_attachments);
    m
}

/// Marks the message as read within the thread and returns those still unread.
pub fn mark_seen(t: Option<&mut Thread>, id: i64) -> usize {
    let Some(t) = t else { return 0 };
    for m in t.messages.iter_mut().filter(|m| m.id == id) {
        m.flags.seen = true;
    }
    t.unread = t.messages.iter().filter(|m| !m.flags.seen).count();
    t.unread
}

/// Column with the lines of a list row (sender and date, subject…), next to the avatar if it has
/// one.
pub fn row_text(row: &gtk::ListBoxRow) -> Option<gtk::Widget> {
    row.child()?.last_child()
}

/// Number of messages next to the sender, if the thread has more than one.
pub fn add_badge(row: &gtk::ListBoxRow, t: &Thread) {
    if t.len() < 2 {
        return;
    }
    let Some(top) = row_text(row).and_then(|b| b.first_child()).and_downcast::<gtk::Box>() else {
        return;
    };
    let badge = gtk::Label::builder()
        .label(t.len().to_string())
        .tooltip_text(trf!("{} messages in the conversation", t.len()))
        .css_classes(["caption", "dim-label"])
        .build();
    // After the sender (first child), before the paperclip and the date.
    top.insert_child_after(&badge, top.first_child().as_ref());
}

/// Strip with the messages of the conversation, to jump between them. `None` if the message
/// is on its own.
pub fn strip(
    service: &Service,
    current: &MessageSummary,
    listed: &[MessageSummary],
    on_open: Rc<dyn Fn(MessageSummary)>,
) -> Option<gtk::Widget> {
    let all = service.settings();
    let (settings, mark_read) = (all.threads, all.reading.mark_read_on_open);
    if !settings.enabled {
        return None;
    }
    let store = service.store();
    let linked = store.thread_of(current.id, settings.other_folders).unwrap_or_default();
    // What is grouped in the list (e.g. by subject) plus what is linked by headers.
    let mut ids = HashSet::new();
    let mut mids = HashSet::new();
    let mut msgs: Vec<MessageSummary> = listed
        .iter()
        .chain(&linked)
        .filter(|m| ids.insert(m.id))
        .filter(|m| {
            m.id == current.id || m.message_id.as_ref().is_none_or(|i| mids.insert(i.clone()))
        })
        .cloned()
        .collect();
    if msgs.len() < 2 {
        return None;
    }
    msgs.sort_by(|a, b| a.date.cmp(&b.date).then(a.id.cmp(&b.id)));
    if settings.newest_first {
        msgs.reverse();
    }
    let folder_names: Vec<(i64, String)> = msgs
        .iter()
        .map(|m| m.folder_id)
        .collect::<HashSet<_>>()
        .into_iter()
        .filter_map(|id| Some((id, folder_label(store.folder(id).ok()?))))
        .collect();
    drop(store);

    let list = gtk::ListBox::builder()
        .css_classes(["boxed-list"])
        .selection_mode(gtk::SelectionMode::Single)
        .build();
    let mut selected = None;
    for m in &msgs {
        let folder = (m.folder_id != current.folder_id)
            .then(|| folder_names.iter().find(|(id, _)| *id == m.folder_id).map(|(_, n)| n.clone()))
            .flatten();
        let mut m = m.clone();
        // The open one is marked as read when opened (if so configured).
        m.flags.seen |= m.id == current.id && mark_read;
        let row = row(&m, folder.as_deref());
        list.append(&row);
        if m.id == current.id {
            selected = Some(row);
        }
    }
    list.select_row(selected.as_ref());
    let n = msgs.len();
    let cur = current.id;
    list.connect_row_activated(move |_, row| {
        if let Some(m) = msgs.get(row.index() as usize).filter(|m| m.id != cur) {
            on_open(m.clone());
        }
    });

    let title = gtk::Label::builder()
        .label(trf!("Conversation · {n} messages", n = n))
        .xalign(0.0)
        .css_classes(["heading"])
        .build();
    let scroll = gtk::ScrolledWindow::builder()
        .child(&list)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(220)
        .build();
    let b = gtk::Box::new(gtk::Orientation::Vertical, 6);
    b.append(&title);
    b.append(&scroll);
    Some(b.upcast())
}

fn row(m: &MessageSummary, folder: Option<&str>) -> gtk::ListBoxRow {
    let sender = m
        .from
        .as_ref()
        .map(|a| a.name.clone().unwrap_or_else(|| a.email.clone()))
        .unwrap_or_else(|| tr("(no sender)").into());
    let date = m.date.with_timezone(&chrono::Local).format("%d/%m %H:%M").to_string();
    let b = gtk::Box::builder()
        .spacing(8)
        .margin_top(6)
        .margin_bottom(6)
        .margin_start(10)
        .margin_end(10)
        .build();
    let who = gtk::Label::builder()
        .label(sender)
        .xalign(0.0)
        .width_chars(14)
        .max_width_chars(20)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build();
    if !m.flags.seen {
        set_bold(&who, true);
    }
    let snippet = gtk::Label::builder()
        .label(&m.snippet)
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["dim-label"])
        .build();
    b.append(&who);
    b.append(&snippet);
    if let Some(f) = folder {
        b.append(&gtk::Label::builder().label(f).css_classes(["caption", "accent"]).build());
    }
    b.append(&gtk::Label::builder().label(date).css_classes(["caption", "dim-label"]).build());
    gtk::ListBoxRow::builder().child(&b).build()
}

/// Arrow to expand the thread in the list (nested view). Placed before the sender. `None` if
/// the thread has a single message or the nested view is off.
pub fn add_expander(
    service: &Service,
    row: &gtk::ListBoxRow,
    t: &Thread,
) -> Option<gtk::ToggleButton> {
    let s = service.settings().threads;
    if !(s.enabled && s.nested) || t.len() < 2 {
        return None;
    }
    let top = row_text(row)?.first_child().and_downcast::<gtk::Box>()?;
    install_css();
    let button = gtk::ToggleButton::builder()
        .icon_name("pan-end-symbolic")
        .tooltip_text(tr("Expand the conversation"))
        .valign(gtk::Align::Center)
        .css_classes(["flat", "thread-expander"])
        .build();
    button.connect_toggled(|b| {
        b.set_icon_name(if b.is_active() { "pan-down-symbolic" } else { "pan-end-symbolic" });
        b.set_tooltip_text(Some(if b.is_active() {
            tr("Collapse the conversation")
        } else {
            tr("Expand the conversation")
        }));
    });
    top.prepend(&button);
    Some(button)
}

/// Removes the bold from the sender in an expanded thread row.
pub fn mark_child_read(row: &gtk::ListBoxRow) {
    let mut w = row.child().and_then(|b| b.first_child());
    while let Some(x) = w {
        if let Some(l) = x.downcast_ref::<gtk::Label>() {
            set_bold(l, false);
        }
        w = x.next_sibling();
    }
}

fn set_bold(l: &gtk::Label, bold: bool) {
    let attrs = gtk::pango::AttrList::new();
    if bold {
        attrs.insert(gtk::pango::AttrInt::new_weight(gtk::pango::Weight::Bold));
    }
    l.set_attributes(Some(&attrs));
}

/// Short folder name, to mark the messages that are not in the list.
fn folder_label(f: rustlook_core::Folder) -> String {
    match f.role {
        Some(FolderRole::Inbox) => trc("short", "Inbox").into(),
        Some(FolderRole::Sent) => tr("Sent").into(),
        Some(FolderRole::Drafts) => tr("Drafts").into(),
        Some(FolderRole::Archive) => tr("Archive").into(),
        Some(FolderRole::Trash) => tr("Trash").into(),
        Some(FolderRole::Junk) => tr("Junk mail").into(),
        _ => f.name,
    }
}

/// The thread with messages from other folders (if so configured), to expand it: that way
/// your replies in Sent appear in their place in the tree. Also returns the folder label of
/// those coming from outside.
pub fn full_thread(service: &Service, t: &Thread) -> Vec<(usize, MessageSummary, Option<String>)> {
    let mut t = t.clone();
    let folder = t.latest().folder_id;
    let store = service.store();
    if service.settings().threads.other_folders {
        let linked = store.thread_of(t.latest().id, true).unwrap_or_default();
        let mut ids: HashSet<i64> = t.messages.iter().map(|m| m.id).collect();
        let mut mids: HashSet<String> =
            t.messages.iter().filter_map(|m| m.message_id.clone()).collect();
        for m in linked {
            if ids.insert(m.id) && m.message_id.as_ref().is_none_or(|i| mids.insert(i.clone())) {
                t.messages.push(m);
            }
        }
        t.messages.sort_by(|a, b| a.date.cmp(&b.date).then(a.id.cmp(&b.id)));
    }
    t.tree()
        .into_iter()
        .map(|(d, m)| {
            let label = (m.folder_id != folder)
                .then(|| store.folder(m.folder_id).ok().map(folder_label))
                .flatten();
            (d, m, label)
        })
        .collect()
}

/// The arrow must not make the row taller.
fn install_css() {
    thread_local!(static DONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
    if DONE.replace(true) {
        return;
    }
    let Some(display) = gtk::gdk::Display::default() else { return };
    let css = gtk::CssProvider::new();
    css.load_from_string("button.thread-expander { min-height: 0; min-width: 0; padding: 0 2px; }");
    gtk::style_context_add_provider_for_display(
        &display,
        &css,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}

/// Row of a message within an expanded thread, indented according to its depth.
pub fn child_row(depth: usize, m: &MessageSummary, folder: Option<&str>) -> gtk::ListBoxRow {
    let sender = m
        .from
        .as_ref()
        .map(|a| a.name.clone().unwrap_or_else(|| a.email.clone()))
        .unwrap_or_else(|| tr("(no sender)").into());
    let date = m.date.with_timezone(&chrono::Local).format("%d/%m %H:%M").to_string();
    let b = gtk::Box::builder()
        .spacing(6)
        .margin_top(3)
        .margin_bottom(3)
        // The first level lines up with the sender of the thread's row.
        .margin_start(30 + 16 * depth.min(8) as i32)
        .build();
    if depth > 0 {
        b.append(&gtk::Label::builder().label("↳").css_classes(["dim-label"]).build());
    }
    let who = gtk::Label::builder()
        .label(sender)
        .xalign(0.0)
        .max_width_chars(18)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build();
    if !m.flags.seen {
        set_bold(&who, true);
    }
    b.append(&who);
    b.append(
        &gtk::Label::builder()
            .label(&m.snippet)
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["dim-label", "caption"])
            .build(),
    );
    if m.has_attachments {
        b.append(&gtk::Image::from_icon_name("mail-attachment-symbolic"));
    }
    if let Some(f) = folder {
        b.append(&gtk::Label::builder().label(f).css_classes(["caption", "accent"]).build());
    }
    b.append(&gtk::Label::builder().label(date).css_classes(["dim-label", "caption"]).build());
    gtk::ListBoxRow::builder().child(&b).css_classes(["thread-child"]).build()
}

#[cfg(test)]
mod tests {
    use super::Expansion;

    #[test]
    fn threads_follow_the_setting_until_changed_by_hand() {
        let mut e = Expansion::default();
        assert!(!e.is_open("a"));
        e.set_open("a".into(), true);
        e.set_default(false); // The list reloads.
        assert!(e.is_open("a") && !e.is_open("b"));

        e.set_default(true);
        assert!(e.is_open("a") && e.is_open("b"));
        e.set_open("a".into(), false);
        e.set_default(true); // Collapsed by hand, it stays collapsed on reload.
        assert!(!e.is_open("a") && e.is_open("b"));

        // Back to collapsed: none stays open.
        e.set_open("b".into(), true);
        e.set_default(false);
        assert!(!e.is_open("a") && !e.is_open("b"));
    }
}
