// SPDX-License-Identifier: GPL-3.0-or-later
//! Text with formatting in the composer: bold, lists, links and embedded images.
//!
//! The text lives in a normal `gtk::TextBuffer`: the formatting is tags, and list markers
//! ("• ", "1. ") are text with their own tag, so whoever reads the buffer gets readable text.
//! Tags of other modules are left alone.

use crate::attachments::{mime_type, pick_paths};
use crate::shortcuts::{self, Command};
use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gdk, gdk_pixbuf, gio, glib, graphene};
use rustlook_core::AttachmentData;
use rustlook_core::config::ComposeFormat;
use rustlook_core::rich::{ListKind, Paragraph, RichText, Span, Style, normalize_url};
use rustlook_i18n::{tr, trf};
use std::cell::{Cell, OnceCell};
use std::rc::Rc;

const BOLD: &str = "rich-bold";
const ITALIC: &str = "rich-italic";
const UNDERLINE: &str = "rich-underline";
const STRIKE: &str = "rich-strike";
const STYLES: [&str; 4] = [BOLD, ITALIC, UNDERLINE, STRIKE];
const BULLET: &str = "rich-bullet";
const NUMBER: &str = "rich-number";
/// Start of the name of a link's tag; the address comes after it.
const LINK: &str = "rich-link:";

/// Widest an image is shown, here and in the message.
const MAX_IMAGE_WIDTH: i32 = 560;
/// What mail programs know how to show.
const IMAGE_TYPES: [&str; 4] = ["image/png", "image/jpeg", "image/gif", "image/webp"];

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct InlineImage {
        pub content: OnceCell<(gdk::Texture, AttachmentData)>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for InlineImage {
        const NAME: &'static str = "RustlookInlineImage";
        type Type = super::InlineImage;
        type Interfaces = (gdk::Paintable,);
    }

    impl ObjectImpl for InlineImage {}

    impl PaintableImpl for InlineImage {
        fn intrinsic_width(&self) -> i32 {
            self.content.get().map_or(0, |(t, _)| t.width().min(MAX_IMAGE_WIDTH))
        }

        fn intrinsic_height(&self) -> i32 {
            let Some((t, _)) = self.content.get() else { return 0 };
            let height = f64::from(t.height()) * f64::from(self.intrinsic_width())
                / f64::from(t.width().max(1));
            (height.round() as i32).max(1)
        }

        fn snapshot(&self, snapshot: &gdk::Snapshot, width: f64, height: f64) {
            let snapshot = snapshot.downcast_ref::<gtk::Snapshot>();
            if let (Some(s), Some((t, _))) = (snapshot, self.content.get()) {
                let area = graphene::Rect::new(0.0, 0.0, width as f32, height as f32);
                s.append_scaled_texture(t, gtk::gsk::ScalingFilter::Trilinear, &area);
            }
        }
    }
}

glib::wrapper! {
    /// Image inside the text, with the attachment it is sent as.
    pub struct InlineImage(ObjectSubclass<imp::InlineImage>) @implements gdk::Paintable;
}

impl InlineImage {
    fn new(data: AttachmentData) -> Result<Self, glib::Error> {
        let bytes = gio::MemoryInputStream::from_bytes(&glib::Bytes::from(&data.data));
        let pixbuf = gdk_pixbuf::Pixbuf::from_stream(&bytes, gio::Cancellable::NONE)?;
        // Photos from phones say in their metadata which side is up.
        let pixbuf = pixbuf.apply_embedded_orientation().unwrap_or(pixbuf);
        let image: Self = glib::Object::new();
        let _ = image.imp().content.set((gdk::Texture::for_pixbuf(&pixbuf), data));
        Ok(image)
    }

    fn data(&self) -> Option<&AttachmentData> {
        self.imp().content.get().map(|(_, d)| d)
    }
}

/// What to put in the message to send.
pub struct Content {
    pub text: String,
    pub html: Option<String>,
    pub images: Vec<AttachmentData>,
}

pub struct Editor {
    /// Formatting bar, to be placed next to the text.
    pub bar: gtk::Box,
    view: gtk::TextView,
    buffer: gtk::TextBuffer,
    format: ComposeFormat,
    toggles: [gtk::ToggleButton; 4],
    bullets: gtk::ToggleButton,
    numbers: gtk::ToggleButton,
    link: gtk::MenuButton,
    status: gtk::Label,
    /// Styles for what is typed next, in the order of `STYLES`.
    typing: Cell<[bool; 4]>,
    /// The editor itself is changing the text.
    busy: Cell<bool>,
    /// Enter was just pressed: line that was split.
    split_line: Cell<Option<i32>>,
    /// Where the cursor was, to know which way it moves.
    cursor: Cell<i32>,
}

impl Editor {
    /// Adds formatting to a text view.
    pub fn attach(view: &gtk::TextView, format: ComposeFormat) -> Rc<Self> {
        let buffer = view.buffer();
        let tag = |name| gtk::TextTag::builder().name(name);
        let table = buffer.tag_table();
        table.add(&tag(BOLD).weight(700).build());
        table.add(&tag(ITALIC).style(gtk::pango::Style::Italic).build());
        table.add(&tag(UNDERLINE).underline(gtk::pango::Underline::Single).build());
        table.add(&tag(STRIKE).strikethrough(true).build());
        for name in [BULLET, NUMBER] {
            table.add(&tag(name).left_margin(40).indent(-18).build());
        }

        let toggle =
            |icon: &str| gtk::ToggleButton::builder().icon_name(icon).focus_on_click(false).build();
        let toggles = [
            toggle("format-text-bold-symbolic"),
            toggle("format-text-italic-symbolic"),
            toggle("format-text-underline-symbolic"),
            toggle("format-text-strikethrough-symbolic"),
        ];
        shortcuts::tooltip(&toggles[0], tr("Bold"), Command::Bold);
        shortcuts::tooltip(&toggles[1], tr("Italic"), Command::Italic);
        shortcuts::tooltip(&toggles[2], tr("Underline"), Command::Underline);
        toggles[3].set_tooltip_text(Some(tr("Strikethrough")));
        let bullets = toggle("view-list-bullet-symbolic");
        bullets.set_tooltip_text(Some(tr("Bulleted list")));
        let numbers = toggle("view-list-ordered-symbolic");
        numbers.set_tooltip_text(Some(tr("Numbered list")));
        let link = gtk::MenuButton::builder().icon_name("insert-link-symbolic").build();
        shortcuts::tooltip(&link, tr("Insert link"), Command::InsertLink);
        let image = gtk::Button::builder()
            .icon_name("insert-image-symbolic")
            .tooltip_text(tr("Insert image"))
            .build();
        let clear = gtk::Button::builder()
            .icon_name("edit-clear-all-symbolic")
            .tooltip_text(tr("Clear formatting"))
            .focus_on_click(false)
            .build();

        let bar = gtk::Box::builder()
            .css_classes(["toolbar"])
            .visible(format != ComposeFormat::Plain)
            .build();
        let separator = || gtk::Separator::new(gtk::Orientation::Vertical);
        for t in &toggles {
            bar.append(t);
        }
        bar.append(&separator());
        bar.append(&bullets);
        bar.append(&numbers);
        bar.append(&separator());
        bar.append(&link);
        bar.append(&image);
        bar.append(&separator());
        bar.append(&clear);
        let status = gtk::Label::builder()
            .css_classes(["error"])
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .margin_start(6)
            .visible(false)
            .build();
        bar.append(&status);

        let editor = Rc::new(Self {
            bar,
            view: view.clone(),
            buffer,
            format,
            toggles,
            bullets,
            numbers,
            link,
            status,
            typing: Cell::default(),
            busy: Cell::new(false),
            split_line: Cell::new(None),
            cursor: Cell::new(0),
        });
        if format != ComposeFormat::Plain {
            editor.connect_bar(&image, &clear);
            editor.connect_buffer();
        }
        editor
    }

    fn connect_bar(self: &Rc<Self>, image: &gtk::Button, clear: &gtk::Button) {
        for (i, t) in self.toggles.iter().enumerate() {
            let e = Rc::downgrade(self);
            // "clicked" and not "toggled": moving the cursor also changes the buttons.
            t.connect_clicked(move |t| {
                if let Some(e) = e.upgrade() {
                    e.set_style(i, t.is_active());
                }
            });
        }
        for (button, kind) in
            [(&self.bullets, ListKind::Bullet), (&self.numbers, ListKind::Numbered)]
        {
            let e = Rc::downgrade(self);
            button.connect_clicked(move |b| {
                if let Some(e) = e.upgrade() {
                    e.set_list(b.is_active().then_some(kind));
                }
            });
        }
        let e = Rc::downgrade(self);
        clear.connect_clicked(move |_| {
            if let Some(e) = e.upgrade() {
                e.clear();
            }
        });
        let e = Rc::downgrade(self);
        image.connect_clicked(move |b| {
            let e = e.clone();
            pick_paths(b, tr("Insert image"), move |paths| {
                let Some(e) = e.upgrade() else { return };
                e.say("");
                for p in paths {
                    let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    match std::fs::read(&p) {
                        Ok(data) => e.insert_image(name.clone(), mime_type(&p, Some(&data)), data),
                        Err(err) => e.say(&format!("{name}: {err}")),
                    }
                }
                e.view.grab_focus();
            });
        });
        let popover = gtk::Popover::new();
        self.link.set_popover(Some(&popover));
        let e = Rc::downgrade(self);
        popover.connect_show(move |p| {
            if let Some(e) = e.upgrade() {
                p.set_child(Some(&e.link_form(p)));
            }
        });
        let view = self.view.downgrade();
        popover.connect_closed(move |_| {
            if let Some(v) = view.upgrade() {
                v.grab_focus();
            }
        });
    }

    fn connect_buffer(self: &Rc<Self>) {
        let e = Rc::downgrade(self);
        self.buffer.connect_closure(
            "insert-text",
            true,
            glib::closure_local!(move |b: gtk::TextBuffer,
                                       end: gtk::TextIter,
                                       text: &str,
                                       _len: i32| {
                let Some(e) = e.upgrade().filter(|e| !e.busy.get()) else { return };
                let mut start = end;
                start.backward_chars(text.chars().count() as i32);
                for (name, on) in STYLES.iter().zip(e.typing.get()) {
                    if on {
                        b.apply_tag_by_name(name, &start, &end);
                    } else {
                        b.remove_tag_by_name(name, &start, &end);
                    }
                }
                // Text that gets inside a marker is not part of it.
                b.remove_tag_by_name(BULLET, &start, &end);
                b.remove_tag_by_name(NUMBER, &start, &end);
                if text == "\n" {
                    e.split_line.set(Some(start.line()));
                }
            }),
        );
        let e = Rc::downgrade(self);
        self.buffer.connect_end_user_action(move |_| {
            let Some(e) = e.upgrade().filter(|e| !e.busy.get()) else { return };
            e.quietly(|| {
                if let Some(line) = e.split_line.take() {
                    e.continue_list(line);
                }
                e.fix_markers();
            });
            e.show_lists();
        });
        let e = Rc::downgrade(self);
        self.buffer.connect_mark_set(move |b, _, mark| {
            let Some(e) = e.upgrade().filter(|e| !e.busy.get()) else { return };
            if *mark != b.get_insert() && *mark != b.selection_bound() {
                return;
            }
            // `has_selection` is still the previous value here.
            if b.selection_bounds().is_none() {
                e.quietly(|| e.skip_marker());
                e.cursor.set(b.cursor_position());
            }
            e.show_state();
        });
        // Images copied elsewhere (a screenshot, for example).
        let e = Rc::downgrade(self);
        self.view.connect_paste_clipboard(move |view| {
            let Some(e) = e.upgrade() else { return };
            let clipboard = view.clipboard();
            let formats = clipboard.formats();
            if formats.contains_type(String::static_type())
                || formats.contain_mime_type("text/plain")
                || formats.contain_mime_type("text/plain;charset=utf-8")
                || !(formats.contains_type(gdk::Texture::static_type())
                    || IMAGE_TYPES.iter().any(|t| formats.contain_mime_type(t)))
            {
                return;
            }
            view.stop_signal_emission_by_name("paste-clipboard");
            clipboard.read_texture_async(gio::Cancellable::NONE, move |t| match t {
                Ok(Some(t)) => {
                    let name = format!("{}.png", tr("image"));
                    e.insert_image(name, "image/png".into(), t.save_to_png_bytes().to_vec());
                }
                Ok(None) => {}
                Err(err) => e.say(&err.to_string()),
            });
        });
    }

    /// Runs `f` without reacting to the changes it makes.
    fn quietly(&self, f: impl FnOnce()) {
        let before = self.busy.replace(true);
        f();
        self.busy.set(before);
    }

    /// Shows a problem in the bar.
    fn say(&self, text: &str) {
        self.status.set_label(text);
        self.status.set_tooltip_text(Some(text));
        self.status.set_visible(!text.is_empty());
    }

    /// Attends the commands with a key.
    pub fn run(&self, command: Command) -> bool {
        if !self.bar.is_visible() {
            return false;
        }
        let style = match command {
            Command::Bold => 0,
            Command::Italic => 1,
            Command::Underline => 2,
            Command::InsertLink => {
                self.link.popup();
                return true;
            }
            _ => return false,
        };
        let button = &self.toggles[style];
        button.set_active(!button.is_active());
        self.set_style(style, button.is_active());
        true
    }

    // --- Styles -----------------------------------------------------------------------------

    fn set_style(&self, i: usize, on: bool) {
        if let Some((start, end)) = self.buffer.selection_bounds() {
            if on {
                self.buffer.apply_tag_by_name(STYLES[i], &start, &end);
            } else {
                self.buffer.remove_tag_by_name(STYLES[i], &start, &end);
            }
            self.touched();
        }
        let mut typing = self.typing.get();
        typing[i] = on;
        self.typing.set(typing);
        self.view.grab_focus();
    }

    /// Changes of tags do not count as changes of the text: this makes the draft be saved.
    fn touched(&self) {
        self.buffer.emit_by_name::<()>("changed", &[]);
    }

    fn clear(&self) {
        let (start, end) = self.selected_or_all();
        for t in self.tags(|n| STYLES.contains(&n) || n.starts_with(LINK)) {
            self.buffer.remove_tag(&t, &start, &end);
        }
        self.typing.set([false; 4]);
        self.set_list_between(None, start.line(), end.line());
        self.touched();
        self.show_state();
    }

    /// The tags whose name passes `filter`.
    fn tags(&self, filter: impl Fn(&str) -> bool) -> Vec<gtk::TextTag> {
        let mut found = Vec::new();
        self.buffer.tag_table().foreach(|t| {
            if t.name().is_some_and(|n| filter(&n)) {
                found.push(t.clone());
            }
        });
        found
    }

    fn selected_or_all(&self) -> (gtk::TextIter, gtk::TextIter) {
        self.buffer.selection_bounds().unwrap_or_else(|| self.buffer.bounds())
    }

    fn has(&self, name: &str, at: &gtk::TextIter) -> bool {
        self.buffer.tag_table().lookup(name).is_some_and(|t| at.has_tag(&t))
    }

    /// Updates the buttons, and the style of what is typed next, for where the cursor is.
    fn show_state(&self) {
        let at = match self.buffer.selection_bounds() {
            Some((start, _)) => start,
            None => {
                // Typing goes on with the style of the previous character.
                let mut i = self.buffer.iter_at_mark(&self.buffer.get_insert());
                if !i.starts_line() {
                    i.backward_char();
                }
                i
            }
        };
        let typing = STYLES.map(|n| self.marker_at(&at).is_none() && self.has(n, &at));
        self.typing.set(typing);
        for (t, on) in self.toggles.iter().zip(typing) {
            t.set_active(on);
        }
        self.show_lists();
    }

    fn show_lists(&self) {
        let (at, _) = self.selected();
        let list = self.list_of(at.line());
        self.bullets.set_active(list == Some(ListKind::Bullet));
        self.numbers.set_active(list == Some(ListKind::Numbered));
    }

    /// The selection, or the cursor twice.
    fn selected(&self) -> (gtk::TextIter, gtk::TextIter) {
        self.buffer.selection_bounds().unwrap_or_else(|| {
            let i = self.buffer.iter_at_mark(&self.buffer.get_insert());
            (i, i)
        })
    }

    // --- Lists ------------------------------------------------------------------------------

    fn marker_at(&self, at: &gtk::TextIter) -> Option<ListKind> {
        if self.has(BULLET, at) {
            Some(ListKind::Bullet)
        } else if self.has(NUMBER, at) {
            Some(ListKind::Numbered)
        } else {
            None
        }
    }

    fn line_start(&self, line: i32) -> gtk::TextIter {
        self.buffer.iter_at_line(line).unwrap_or_else(|| self.buffer.end_iter())
    }

    fn list_of(&self, line: i32) -> Option<ListKind> {
        self.marker_at(&self.line_start(line))
    }

    /// End of the marker that covers `at`, if there is one.
    fn marker_end(&self, at: &gtk::TextIter) -> gtk::TextIter {
        let mut end = *at;
        while self.marker_at(&end).is_some() && !end.ends_line() {
            end.forward_char();
        }
        end
    }

    fn set_list(&self, kind: Option<ListKind>) {
        let (start, end) = self.selected();
        self.set_list_between(kind, start.line(), end.line());
        self.show_lists();
        self.view.grab_focus();
    }

    fn set_list_between(&self, kind: Option<ListKind>, first: i32, last: i32) {
        self.quietly(|| {
            self.buffer.begin_user_action();
            for line in first..=last {
                if self.list_of(line) == kind {
                    continue;
                }
                let mut start = self.line_start(line);
                let mut end = self.marker_end(&start);
                self.buffer.delete(&mut start, &mut end);
                if let Some(k) = kind {
                    self.insert_marker(line, k, 1);
                }
            }
            self.fix_markers();
            self.buffer.end_user_action();
        });
    }

    fn insert_marker(&self, line: i32, kind: ListKind, n: usize) {
        let mut at = self.line_start(line);
        let start = at.offset();
        self.buffer.insert(&mut at, &kind.marker(n));
        let start = self.buffer.iter_at_offset(start);
        for name in STYLES {
            self.buffer.remove_tag_by_name(name, &start, &at);
        }
        let name = if kind == ListKind::Bullet { BULLET } else { NUMBER };
        self.buffer.apply_tag_by_name(name, &start, &at);
    }

    /// After Enter in `line`: the next one is another item, or the list ends if it was empty.
    fn continue_list(&self, line: i32) {
        let Some(kind) = self.list_of(line) else { return };
        let mut start = self.line_start(line);
        let mut end = self.marker_end(&start);
        let next = self.line_start(line + 1);
        if end.ends_line() && next.ends_line() {
            // Removes the marker and the new line: the cursor stays where it was.
            end = next;
            self.buffer.delete(&mut start, &mut end);
        } else {
            self.insert_marker(line + 1, kind, 1);
        }
    }

    /// Removes the markers that were half deleted or are no longer at the start of a line, and
    /// numbers the rest again.
    fn fix_markers(&self) {
        let table = self.buffer.tag_table();
        for (name, kind) in [(BULLET, ListKind::Bullet), (NUMBER, ListKind::Numbered)] {
            let Some(tag) = table.lookup(name) else { continue };
            let mut number = 0;
            let mut last_line = -1;
            let mut at = self.buffer.start_iter();
            loop {
                if !at.starts_tag(Some(&tag))
                    && !(at.forward_to_tag_toggle(Some(&tag)) && at.starts_tag(Some(&tag)))
                {
                    break;
                }
                let mut start = at;
                let mut end = at;
                end.forward_to_tag_toggle(Some(&tag));
                let text = self.buffer.text(&start, &end, true);
                let whole = match kind {
                    ListKind::Bullet => text == kind.marker(1),
                    ListKind::Numbered => text
                        .strip_suffix(". ")
                        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())),
                };
                if !whole || !start.starts_line() {
                    self.buffer.delete(&mut start, &mut end);
                    at = start;
                    continue;
                }
                let line = start.line();
                number = if line == last_line + 1 { number + 1 } else { 1 };
                last_line = line;
                if text != kind.marker(number) {
                    // The new one goes in before removing the old one: the cursor, if it is
                    // right after the marker, does not move.
                    let old = text.chars().count() as i32;
                    self.insert_marker(line, kind, number);
                    let mut start = self.line_start(line);
                    start.forward_chars(kind.marker(number).chars().count() as i32);
                    let mut end = start;
                    end.forward_chars(old);
                    self.buffer.delete(&mut start, &mut end);
                    at = start;
                } else {
                    at = end;
                }
            }
        }
    }

    /// The cursor never stays inside a marker: it jumps to the text or, going back, to the
    /// previous line.
    fn skip_marker(&self) {
        let at = self.buffer.iter_at_mark(&self.buffer.get_insert());
        if self.marker_at(&at).is_none() {
            return;
        }
        let end = self.marker_end(&at);
        let mut target = end;
        if self.cursor.get() == end.offset() && at.offset() + 1 == end.offset() && at.line() > 0 {
            target = self.line_start(at.line());
            target.backward_char();
        }
        self.buffer.place_cursor(&target);
    }

    // --- Links ------------------------------------------------------------------------------

    fn link_tag(&self, at: &gtk::TextIter) -> Option<gtk::TextTag> {
        at.tags().into_iter().find(|t| t.name().is_some_and(|n| n.starts_with(LINK)))
    }

    fn tag_for(&self, url: &str) -> gtk::TextTag {
        let name = format!("{LINK}{url}");
        let table = self.buffer.tag_table();
        table.lookup(&name).unwrap_or_else(|| {
            let tag = gtk::TextTag::builder()
                .name(&name)
                .foreground("#3584e4")
                .underline(gtk::pango::Underline::Single)
                .build();
            table.add(&tag);
            tag
        })
    }

    /// The link under the cursor or the selection, and its limits.
    fn current_link(&self) -> Option<(gtk::TextTag, gtk::TextIter, gtk::TextIter)> {
        let (at, _) = self.selected();
        let mut before = at;
        before.backward_char();
        let (tag, mut start) = self
            .link_tag(&at)
            .map(|t| (t, at))
            .or_else(|| Some((self.link_tag(&before)?, before)))?;
        let mut end = start;
        if !start.starts_tag(Some(&tag)) {
            start.backward_to_tag_toggle(Some(&tag));
        }
        end.forward_to_tag_toggle(Some(&tag));
        Some((tag, start, end))
    }

    fn set_link(&self, start: i32, end: i32, url: Option<&str>, text: &str) {
        self.buffer.begin_user_action();
        let (mut from, mut to) =
            (self.buffer.iter_at_offset(start), self.buffer.iter_at_offset(end));
        for t in self.tags(|n| n.starts_with(LINK)) {
            self.buffer.remove_tag(&t, &from, &to);
        }
        if let Some(url) = url {
            // The text is only replaced if it changed: that way it keeps its style and images.
            if self.buffer.text(&from, &to, false) != text {
                self.buffer.delete(&mut from, &mut to);
                self.buffer.insert(&mut from, text);
                to = from;
                from = self.buffer.iter_at_offset(start);
            }
            self.buffer.apply_tag(&self.tag_for(url), &from, &to);
            self.buffer.place_cursor(&to);
        }
        self.buffer.end_user_action();
        self.touched();
    }

    fn link_form(self: &Rc<Self>, popover: &gtk::Popover) -> gtk::Box {
        let current = self.current_link();
        let (start, end) = match &current {
            Some((_, s, e)) => (*s, *e),
            None => {
                let (s, e) = self.selected();
                // The marker of a list cannot be part of a link.
                (if s < e { self.marker_end(&s) } else { s }, e)
            }
        };
        let shown = self.buffer.text(&start, &end, false).to_string();
        let (start, end) = (start.offset(), end.offset());
        let old = current.and_then(|(t, _, _)| Some(t.name()?.strip_prefix(LINK)?.to_string()));
        // An address already selected needs no typing.
        let guess = old.clone().or_else(|| normalize_url(&shown)).unwrap_or_default();

        let form = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .width_request(300)
            .build();
        let url = gtk::Entry::builder()
            .placeholder_text(tr("Address (https://…)"))
            .text(&guess)
            .activates_default(true)
            .build();
        let text = gtk::Entry::builder()
            .placeholder_text(tr("Text to show"))
            .text(&shown)
            .activates_default(true)
            // Several lines do not fit here: they keep their text.
            .visible(!shown.contains('\n'))
            .build();
        let buttons = gtk::Box::builder().spacing(6).halign(gtk::Align::End).build();
        if old.is_some() {
            let remove = gtk::Button::builder().label(tr("Remove link")).build();
            let (e, p) = (Rc::downgrade(self), popover.clone());
            remove.connect_clicked(move |_| {
                if let Some(e) = e.upgrade() {
                    e.set_link(start, end, None, "");
                }
                p.popdown();
            });
            buttons.append(&remove);
        }
        let ok =
            gtk::Button::builder().label(tr("Insert")).css_classes(["suggested-action"]).build();
        if old.is_some() {
            ok.set_label(tr("Change"));
        }
        buttons.append(&ok);
        {
            let (e, p, url, text) =
                (Rc::downgrade(self), popover.clone(), url.clone(), text.clone());
            ok.connect_clicked(move |_| {
                let Some(e) = e.upgrade() else { return };
                let Some(address) = normalize_url(&url.text()) else {
                    url.add_css_class("error");
                    url.grab_focus();
                    return;
                };
                let label = if shown.contains('\n') { shown.clone() } else { text.text().into() };
                let label = if label.trim().is_empty() { url.text().trim().into() } else { label };
                e.set_link(start, end, Some(&address), &label);
                p.popdown();
            });
        }
        url.connect_changed(|u| u.remove_css_class("error"));
        form.append(&url);
        form.append(&text);
        form.append(&buttons);
        popover.set_default_widget(Some(&ok));
        // Once it is on screen: before, it cannot take the focus.
        url.connect_map(|u| {
            let u = u.clone();
            glib::idle_add_local_once(move || {
                u.grab_focus();
            });
        });
        form
    }

    // --- Images -----------------------------------------------------------------------------

    fn insert_image(&self, name: String, content_type: String, data: Vec<u8>) {
        if !IMAGE_TYPES.contains(&content_type.as_str()) {
            self.say(&trf!("{name}: only PNG, JPEG, GIF and WebP images", name = name));
            return;
        }
        let id = format!("{}@rustlook", glib::uuid_string_random());
        let data = AttachmentData {
            filename: Some(name.clone()),
            content_type,
            content_id: Some(id),
            data,
        };
        match InlineImage::new(data) {
            Ok(image) => {
                let mut at = self.buffer.iter_at_mark(&self.buffer.get_insert());
                self.put_image(&mut at, &image);
                self.touched();
            }
            Err(e) => self.say(&format!("{name}: {e}")),
        }
    }

    /// The undo history only knows about text, so it starts again after an image.
    fn put_image(&self, at: &mut gtk::TextIter, image: &InlineImage) {
        self.buffer.begin_irreversible_action();
        self.buffer.insert_paintable(at, image);
        self.buffer.end_irreversible_action();
    }

    // --- Reading and writing ----------------------------------------------------------------

    /// Puts a message in the editor. Returns the attachments that are not in the text.
    pub fn load(
        &self,
        text: &str,
        html: Option<&str>,
        attachments: &[AttachmentData],
    ) -> Vec<AttachmentData> {
        let html = html.filter(|_| self.format != ComposeFormat::Plain);
        let rich = html.map_or_else(|| RichText::from_plain(text), RichText::from_html);
        self.quietly(|| {
            self.buffer.begin_irreversible_action();
            self.buffer.set_text("");
            self.buffer.end_irreversible_action();
        });
        self.append_rich(&rich, attachments)
    }

    /// Adds HTML below what is written, with the formatting that can be edited here. Returns the
    /// attachments that are not in the text.
    pub fn append_html(&self, html: &str, attachments: &[AttachmentData]) -> Vec<AttachmentData> {
        let mut rich = RichText::from_html(html);
        rich.paragraphs.splice(0..0, [Paragraph::default(), Paragraph::default()]);
        self.append_rich(&rich, attachments)
    }

    /// Adds text from the end of the last line.
    fn append_rich(&self, rich: &RichText, attachments: &[AttachmentData]) -> Vec<AttachmentData> {
        let mut rest = attachments.to_vec();
        let first = self.buffer.line_count() - 1;
        self.quietly(|| {
            self.buffer.begin_irreversible_action();
            for (line, p) in rich.paragraphs.iter().enumerate() {
                let mut end = self.buffer.end_iter();
                if line > 0 {
                    self.buffer.insert(&mut end, "\n");
                }
                for s in &p.spans {
                    let mut end = self.buffer.end_iter();
                    match s {
                        Span::Text { text, style } => self.append(text, style),
                        Span::Image { content_id, name, .. } => {
                            let found =
                                rest.iter().position(|a| a.content_id.as_ref() == Some(content_id));
                            match found.map(|i| (i, InlineImage::new(rest[i].clone()))) {
                                Some((i, Ok(image))) => {
                                    rest.remove(i);
                                    self.buffer.insert_paintable(&mut end, &image);
                                }
                                // It stays among the attachments, if it is there.
                                _ => self.append(&format!("[{name}]"), &Style::default()),
                            }
                        }
                    }
                }
                if let Some(kind) = p.list {
                    self.insert_marker(first + line as i32, kind, 1);
                }
            }
            self.fix_markers();
            self.buffer.end_irreversible_action();
        });
        for a in &mut rest {
            a.content_id = None;
        }
        rest
    }

    fn append(&self, text: &str, style: &Style) {
        let mut end = self.buffer.end_iter();
        let start = end.offset();
        self.buffer.insert(&mut end, text);
        let start = self.buffer.iter_at_offset(start);
        let on = [style.bold, style.italic, style.underline, style.strike];
        for (name, _) in STYLES.iter().zip(on).filter(|(_, on)| *on) {
            self.buffer.apply_tag_by_name(name, &start, &end);
        }
        if let Some(url) = &style.link {
            self.buffer.apply_tag(&self.tag_for(url), &start, &end);
        }
    }

    /// Replaces the first `old` text with `new`, keeping the formatting of everything else.
    pub fn replace_first(buffer: &gtk::TextBuffer, old: &str, new: &str) {
        let (start, end) = buffer.bounds();
        // `slice`, unlike `text`, has a character for each image: the positions match.
        let all = buffer.slice(&start, &end, true);
        let Some(i) = all.find(old).filter(|_| !old.is_empty()) else { return };
        let at = all[..i].chars().count() as i32;
        let mut from = buffer.iter_at_offset(at);
        let mut to = buffer.iter_at_offset(at + old.chars().count() as i32);
        buffer.delete(&mut from, &mut to);
        buffer.insert(&mut from, new);
    }

    /// What is written, as text with formatting, and its images.
    fn document(&self) -> (RichText, Vec<AttachmentData>) {
        let mut images: Vec<AttachmentData> = Vec::new();
        let mut paragraphs = Vec::new();
        for line in 0..self.buffer.line_count() {
            let start = self.line_start(line);
            let mut p = Paragraph { list: self.marker_at(&start), ..Default::default() };
            let mut at = self.marker_end(&start);
            while !at.ends_line() {
                let mut next = at;
                if let Some(image) = at.paintable().and_downcast::<InlineImage>() {
                    next.forward_char();
                    if let Some(data) = image.data() {
                        let id = data.content_id.clone().unwrap_or_default();
                        // The same image pasted twice is sent once.
                        if !images.iter().any(|i| i.content_id == data.content_id) {
                            images.push(data.clone());
                        }
                        p.spans.push(Span::Image {
                            content_id: id,
                            name: data.filename.clone().unwrap_or_else(|| tr("image").into()),
                            width: u32::try_from(image.intrinsic_width()).ok(),
                        });
                    }
                } else {
                    let style = self.style_at(&at);
                    next.forward_char();
                    while !next.ends_line()
                        && next.paintable().is_none()
                        && !next.toggles_tag(None::<&gtk::TextTag>)
                    {
                        next.forward_char();
                    }
                    // Without the character left where there was an image or widget.
                    p.push_text(
                        &self.buffer.text(&at, &next, true).replace('\u{fffc}', ""),
                        &style,
                    );
                }
                at = next;
            }
            paragraphs.push(p);
        }
        (RichText { paragraphs }, images)
    }

    fn style_at(&self, at: &gtk::TextIter) -> Style {
        Style {
            bold: self.has(BOLD, at),
            italic: self.has(ITALIC, at),
            underline: self.has(UNDERLINE, at),
            strike: self.has(STRIKE, at),
            link: self.link_tag(at).and_then(|t| Some(t.name()?.strip_prefix(LINK)?.to_string())),
        }
    }

    pub fn content(&self) -> Content {
        let (rich, images) = self.document();
        let html = match self.format {
            ComposeFormat::Plain => false,
            ComposeFormat::Html => true,
            ComposeFormat::Auto => rich.is_formatted(),
        };
        Content { text: rich.to_plain(), html: html.then(|| rich.to_html()), images }
    }
}

// GTK needs a screen and a single thread: a single test, skipped where there is no screen (run it
// with `xvfb-run cargo test`).
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    fn editor() -> Rc<Editor> {
        Editor::attach(&gtk::TextView::new(), ComposeFormat::Auto)
    }

    /// Types like the keyboard does.
    fn type_text(e: &Editor, text: &str) {
        for c in text.chars() {
            e.view.emit_insert_at_cursor(&c.to_string());
        }
    }

    fn cursor_to(e: &Editor, line: i32, column: i32) {
        let at = e.buffer.iter_at_line_offset(line, column).unwrap();
        e.buffer.place_cursor(&at);
    }

    fn select(e: &Editor, from: i32, to: i32) {
        let (a, b) = (e.buffer.iter_at_offset(from), e.buffer.iter_at_offset(to));
        e.buffer.select_range(&a, &b);
    }

    fn html(e: &Editor) -> String {
        let html = e.content().html.unwrap_or_default().replace('\n', "");
        html.replace("<html><body>", "").replace("</body></html>", "")
    }

    fn png() -> Vec<u8> {
        let p = gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, false, 8, 1120, 300).unwrap();
        p.fill(0x3584_e4ff);
        gdk::Texture::for_pixbuf(&p).save_to_png_bytes().to_vec()
    }

    #[test]
    fn writing() {
        if gtk::init().is_err() {
            eprintln!("no screen: skipped");
            return;
        }

        // Without formatting, no HTML.
        let e = editor();
        type_text(&e, "Hola");
        assert_eq!((e.content().text.as_str(), e.content().html), ("Hola", None));

        // Bold only for what is typed while it is on.
        assert!(e.run(Command::Bold));
        type_text(&e, " a ti");
        assert!(e.run(Command::Bold));
        type_text(&e, ".");
        assert_eq!(html(&e), "<div>Hola<b> a ti</b>.</div>");
        cursor_to(&e, 0, 6);
        assert!(e.toggles[0].is_active());
        type_text(&e, "x");
        cursor_to(&e, 0, 2);
        assert!(!e.toggles[0].is_active());
        assert_eq!(html(&e), "<div>Hola<b> ax ti</b>.</div>");
        select(&e, 0, 4);
        e.run(Command::Italic);
        assert_eq!(html(&e), "<div><i>Hola</i><b> ax ti</b>.</div>");
        e.buffer.place_cursor(&e.buffer.end_iter());
        e.clear();
        assert_eq!(e.content().html, None);

        // Lists: Enter adds items, numbers them, and ends the list on an empty one.
        let e = editor();
        type_text(&e, "uno");
        e.set_list(Some(ListKind::Numbered));
        type_text(&e, " y\ndos\ntres\n\nfin");
        assert_eq!(e.content().text, "1. uno y\n2. dos\n3. tres\nfin");
        assert_eq!(html(&e), "<ol><li>uno y</li><li>dos</li><li>tres</li></ol><div>fin</div>");
        // Enter in the middle renumbers what follows, and the cursor stays in its place.
        cursor_to(&e, 0, 6);
        type_text(&e, "\nnuevo ");
        assert_eq!(e.content().text, "1. uno\n2. nuevo  y\n3. dos\n4. tres\nfin");
        // Backspace at the start of an item removes its marker, all of it.
        cursor_to(&e, 1, 3);
        e.view.emit_backspace();
        assert_eq!(e.content().text, "1. uno\nnuevo  y\n1. dos\n2. tres\nfin");
        // Home goes after the marker; left from there, to the previous line.
        cursor_to(&e, 2, 0);
        type_text(&e, "los ");
        assert_eq!(e.content().text, "1. uno\nnuevo  y\n1. los dos\n2. tres\nfin");
        cursor_to(&e, 2, 3);
        cursor_to(&e, 2, 2);
        assert_eq!(e.buffer.iter_at_mark(&e.buffer.get_insert()).line(), 1);
        // From one kind to the other, and off.
        select(&e, 0, e.buffer.char_count());
        e.set_list(Some(ListKind::Bullet));
        assert_eq!(e.content().text, "• uno\n• nuevo  y\n• los dos\n• tres\n• fin");
        select(&e, 0, e.buffer.char_count());
        e.set_list(None);
        assert_eq!(e.content().html, None);
        // More than nine.
        let e = editor();
        e.set_list(Some(ListKind::Numbered));
        type_text(&e, "a\nb\nc\nd\ne\nf\ng\nh\ni\nj\nk");
        assert!(e.content().text.ends_with("9. i\n10. j\n11. k"), "{}", e.content().text);
        cursor_to(&e, 0, 3);
        e.view.emit_backspace();
        assert!(e.content().text.ends_with("8. i\n9. j\n10. k"), "{}", e.content().text);

        // Undoing never breaks the text.
        while e.buffer.can_undo() {
            e.buffer.undo();
        }
        assert_eq!(e.content().text.trim(), "");
        while e.buffer.can_redo() {
            e.buffer.redo();
        }

        // Links.
        let e = editor();
        type_text(&e, "ver la web");
        select(&e, 7, 10);
        e.set_link(7, 10, Some("https://example.com"), "web");
        type_text(&e, " ya");
        assert_eq!(e.content().text, "ver la web (https://example.com) ya");
        assert_eq!(html(&e), "<div>ver la <a href=\"https://example.com\">web</a> ya</div>");
        cursor_to(&e, 0, 8);
        let (_, a, b) = e.current_link().unwrap();
        assert_eq!((a.offset(), b.offset()), (7, 10));
        e.set_link(7, 10, Some("https://example.org"), "página");
        assert_eq!(html(&e), "<div>ver la <a href=\"https://example.org\">página</a> ya</div>");
        e.set_link(7, 13, None, "");
        assert_eq!(e.content().html, None);

        // Images: shown smaller, sent whole, and back from a saved draft.
        let e = editor();
        type_text(&e, "Foto: ");
        e.insert_image("a.txt".into(), "text/plain".into(), b"x".to_vec());
        assert!(e.status.is_visible() && e.content().images.is_empty());
        let data = png();
        e.insert_image("a.png".into(), "image/png".into(), data.clone());
        type_text(&e, " fin");
        let c = e.content();
        assert_eq!(c.text, "Foto: [a.png] fin");
        assert_eq!((c.images.len(), &c.images[0].data), (1, &data));
        assert!(c.html.as_ref().unwrap().contains("width=\"560\""));
        let file = AttachmentData {
            filename: Some("b.pdf".into()),
            content_type: "application/pdf".into(),
            content_id: None,
            data: vec![1],
        };
        let all = [c.images[0].clone(), file.clone()];
        let e = editor();
        assert_eq!(e.load(&c.text, c.html.as_deref(), &all), [file]);
        assert_eq!((e.content().text, e.content().html), (c.text.clone(), c.html.clone()));
        assert_eq!(e.content().images, c.images);
        // The signature is changed around the image without losing it.
        e.buffer.insert(&mut e.buffer.end_iter(), "\n\n-- \nAna");
        Editor::replace_first(&e.buffer, "\n\n-- \nAna", "\n\n-- \nLuis");
        assert!(e.content().text.ends_with("fin\n\n-- \nLuis"));
        assert_eq!(e.content().images.len(), 1);

        // The original of a reply, below what is already written.
        let e = editor();
        type_text(&e, "Hola");
        let quoted = "<div>Ana:</div><blockquote><p>uno <b>dos</b></p></blockquote>\
                      <ol><li>a<li>b <img src=\"cid:x\" alt=\"x\"></ol>";
        let bad = AttachmentData { content_id: Some("x".into()), ..c.images[0].clone() };
        let bad = AttachmentData { data: b"x".to_vec(), ..bad };
        assert_eq!(e.append_html(quoted, std::slice::from_ref(&bad)).len(), 1);
        assert_eq!(e.content().text, "Hola\n\nAna:\n> uno dos\n> \n1. a\n2. b [x]");
        assert!(html(&e).contains("uno <b>dos</b>"), "{}", html(&e));

        // In plain text, the image goes as an attachment.
        let e = Editor::attach(&gtk::TextView::new(), ComposeFormat::Plain);
        let rest = e.load(&c.text, c.html.as_deref(), &c.images);
        assert_eq!((rest.len(), &rest[0].content_id), (1, &None));
        assert!(!e.run(Command::Bold));
        assert_eq!((e.content().text, e.content().html), (c.text, None));
    }
}
