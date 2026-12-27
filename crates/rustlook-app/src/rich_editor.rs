// SPDX-License-Identifier: GPL-3.0-or-later
//! Text with formatting in the composer: styles, lists, quotes, tables, links and embedded
//! images.
//!
//! The text lives in a normal `gtk::TextBuffer`: the formatting is tags, and list markers
//! ("• ", "1. ") are text with their own tag, so whoever reads the buffer gets readable text.
//! Tables and horizontal lines are widgets in a line of their own. Tags of other modules are
//! left alone.

mod bar;
mod content;
mod table;

pub use content::{Piece, SignaturePlace};

use bar::Bar;
use table::{Place, TableView};

use crate::shortcuts::Command;
use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gdk, gdk_pixbuf, gio, glib, graphene};
use rustlook_core::AttachmentData;
use rustlook_core::config::ComposeFormat;
use rustlook_core::rich::{
    Align, Block, LineStyle, ListKind, Paragraph, RichText, Size, Span, Style, Table, normalize_url,
};
use rustlook_i18n::{tr, trf};
use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;

type CellHook = Rc<dyn Fn(&gtk::TextView)>;
type Flag = fn(&mut Style) -> &mut bool;
/// Styles that are on or off, with the name of their tag.
const FLAGS: [(&str, Flag); 5] = [
    ("rich-bold", |s| &mut s.bold),
    ("rich-italic", |s| &mut s.italic),
    ("rich-underline", |s| &mut s.underline),
    ("rich-strike", |s| &mut s.strike),
    ("rich-mono", |s| &mut s.mono),
];
/// Start of the names of the tags with a value, which comes after it.
const SIZE: &str = "rich-size:";
const COLOR: &str = "rich-color:";
const HIGHLIGHT: &str = "rich-highlight:";
/// Tags of whole lines.
const HEADINGS: [&str; 3] = ["rich-h1", "rich-h2", "rich-h3"];
const CENTER: &str = "rich-center";
const RIGHT: &str = "rich-right";
const QUOTE: &str = "rich-quote";
const BULLET: &str = "rich-bullet";
const NUMBER: &str = "rich-number";
/// Start of the name of a link's tag; the address comes after it.
const LINK: &str = "rich-link:";

/// Widest an image is shown, here and in the message.
const MAX_IMAGE_WIDTH: i32 = 560;
/// The same inside a table.
const MAX_CELL_IMAGE_WIDTH: i32 = 160;
/// Width of the tables until the size of the window is known.
const TABLE_WIDTH: i32 = 560;
/// Character that takes the place of an image or a widget in the text.
const OBJECT: char = '\u{fffc}';
/// What mail programs know how to show.
const IMAGE_TYPES: [&str; 4] = ["image/png", "image/jpeg", "image/gif", "image/webp"];

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct InlineImage {
        pub content: OnceCell<(gdk::Texture, AttachmentData)>,
        pub in_cell: Cell<bool>,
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
            let max = if self.in_cell.get() { MAX_CELL_IMAGE_WIDTH } else { MAX_IMAGE_WIDTH };
            self.content.get().map_or(0, |(t, _)| t.width().min(max))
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
    fn new(data: AttachmentData, in_cell: bool) -> Result<Self, glib::Error> {
        let bytes = gio::MemoryInputStream::from_bytes(&glib::Bytes::from(&data.data));
        let pixbuf = gdk_pixbuf::Pixbuf::from_stream(&bytes, gio::Cancellable::NONE)?;
        // Photos from phones say in their metadata which side is up.
        let pixbuf = pixbuf.apply_embedded_orientation().unwrap_or(pixbuf);
        let image: Self = glib::Object::new();
        image.imp().in_cell.set(in_cell);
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

/// A change of the style of the text.
enum Change {
    /// The style of `FLAGS` with this number.
    Flag(usize, bool),
    Size(Size),
    Color(Option<String>),
    Highlight(Option<String>),
}

/// Something that takes a line of the text.
#[derive(Clone)]
enum Widget {
    Rule(gtk::Separator),
    Table(Rc<TableView>),
}

/// Deletion that included something that is not text.
struct Deleted {
    at: i32,
    piece: Piece,
    /// The undo history has not started again yet.
    new: bool,
}

pub struct Editor {
    /// Formatting bar, to be placed next to the text.
    pub bar: gtk::Box,
    tools: Rc<Bar>,
    view: gtk::TextView,
    buffer: gtk::TextBuffer,
    format: ComposeFormat,
    /// Where it is, if it is a cell of a table.
    cell: Option<Place>,
    /// Style of what is typed next.
    typing: RefCell<Style>,
    /// Formatting of the last line, which has no text to carry it when it is empty.
    last_line: Cell<LineStyle>,
    /// The editor itself is changing the text.
    busy: Cell<bool>,
    /// Enter was just pressed: line that was split.
    split_line: Cell<Option<i32>>,
    /// Where the cursor was, to know which way it moves.
    cursor: Cell<i32>,
    widgets: RefCell<Vec<(gtk::TextChildAnchor, Widget)>>,
    /// Formatting of the line whose text is being deleted, in case it is left empty.
    emptied: Cell<Option<LineStyle>>,
    /// Room for the tables and lines.
    width: Cell<i32>,
    deleted: RefCell<Option<Deleted>>,
    /// Around the signature.
    signature: RefCell<Option<(gtk::TextMark, gtk::TextMark)>>,
    /// Called with the text view of each new cell.
    on_cell: RefCell<Option<CellHook>>,
}

impl Editor {
    /// Adds formatting to a text view.
    pub fn attach(view: &gtk::TextView, format: ComposeFormat) -> Rc<Self> {
        let tools = Bar::new(format != ComposeFormat::Plain);
        let editor = Self::build(view, format, tools, None);
        editor.activate();
        if format != ComposeFormat::Plain {
            editor.follow_width();
        }
        editor
    }

    /// Editor of a cell of a table in `outside`.
    fn for_cell(outside: &Rc<Self>, view: &gtk::TextView, place: Place) -> Rc<Self> {
        let editor = Self::build(view, outside.format, outside.tools.clone(), Some(place));
        if let Some(f) = outside.on_cell.borrow().as_ref() {
            f(view);
        }
        editor
    }

    fn build(
        view: &gtk::TextView,
        format: ComposeFormat,
        tools: Rc<Bar>,
        cell: Option<Place>,
    ) -> Rc<Self> {
        let buffer = view.buffer();
        let tag = |name| gtk::TextTag::builder().name(name);
        let table = buffer.tag_table();
        // Those of lines go first: the ones added later win.
        for (name, scale) in HEADINGS.into_iter().zip([1.8, 1.45, 1.2]) {
            table.add(&tag(name).weight(700).scale(scale).build());
        }
        table.add(&tag(CENTER).justification(gtk::Justification::Center).build());
        table.add(&tag(RIGHT).justification(gtk::Justification::Right).build());
        table.add(
            &tag(QUOTE)
                .left_margin(18)
                .accumulative_margin(true)
                .paragraph_background_rgba(&gdk::RGBA::new(0.5, 0.5, 0.5, 0.16))
                .build(),
        );
        for name in [BULLET, NUMBER] {
            table.add(&tag(name).left_margin(40).indent(-18).accumulative_margin(true).build());
        }
        let flags = [
            tag(FLAGS[0].0).weight(700),
            tag(FLAGS[1].0).style(gtk::pango::Style::Italic),
            tag(FLAGS[2].0).underline(gtk::pango::Underline::Single),
            tag(FLAGS[3].0).strikethrough(true),
            tag(FLAGS[4].0).family("Monospace"),
        ];
        for t in flags {
            table.add(&t.build());
        }

        let editor = Rc::new(Self {
            bar: tools.widget.clone(),
            tools,
            view: view.clone(),
            buffer,
            format,
            cell,
            typing: RefCell::default(),
            last_line: Cell::default(),
            busy: Cell::new(false),
            split_line: Cell::new(None),
            cursor: Cell::new(0),
            widgets: RefCell::default(),
            emptied: Cell::new(None),
            width: Cell::new(TABLE_WIDTH),
            deleted: RefCell::default(),
            signature: RefCell::default(),
            on_cell: RefCell::default(),
        });
        if format != ComposeFormat::Plain {
            editor.connect_buffer();
            editor.connect_deleted();
            let e = Rc::downgrade(&editor);
            let focus = gtk::EventControllerFocus::new();
            // "enter" would also be about the tables inside.
            focus.connect_is_focus_notify(move |f| {
                let Some(e) = e.upgrade() else { return };
                if f.is_focus() {
                    e.view.remove_css_class("rich-in-cell");
                    e.activate();
                } else if f.contains_focus() {
                    // Otherwise its cursor is drawn, as tall as the table.
                    e.view.add_css_class("rich-in-cell");
                }
            });
            view.add_controller(focus);
        }
        editor
    }

    /// Calls `f` with the text view of each cell of the tables. To be set before `load`.
    pub fn on_cell(&self, f: impl Fn(&gtk::TextView) + 'static) {
        self.on_cell.replace(Some(Rc::new(f)));
    }

    /// The bar works on this text from now on.
    fn activate(self: &Rc<Self>) {
        self.tools.active.replace(Rc::downgrade(self));
        self.show_state();
    }

    /// Tables and horizontal lines are as wide as the text.
    fn follow_width(self: &Rc<Self>) {
        let e = Rc::downgrade(self);
        self.view.connect_hadjustment_notify(move |v| {
            let Some(a) = v.hadjustment() else { return };
            let e = e.clone();
            a.connect_page_size_notify(move |a| {
                // It is being placed right now: the change has to wait.
                let (e, width) = (e.clone(), a.page_size() as i32);
                glib::idle_add_local_once(move || {
                    if let Some(e) = e.upgrade() {
                        e.set_width(width);
                    }
                });
            });
        });
    }

    fn set_width(&self, page: i32) {
        let width = page - self.view.left_margin() - self.view.right_margin() - 4;
        if width <= 0 || width == self.width.replace(width) {
            return;
        }
        for (_, w) in self.widgets.borrow().iter() {
            match w {
                Widget::Rule(s) => s.set_width_request(width),
                Widget::Table(t) => t.set_width(width),
            }
        }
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
                e.apply_style(&e.typing.borrow(), &start, &end);
                // Text that gets inside a marker is not part of it.
                b.remove_tag_by_name(BULLET, &start, &end);
                b.remove_tag_by_name(NUMBER, &start, &end);
                // Nor is the formatting of the line lost.
                let line = if !start.starts_line() {
                    e.tagged_line(&e.line_start(start.line()))
                } else if !end.is_end() {
                    e.tagged_line(&end)
                } else {
                    e.last_line.get()
                };
                // After a title comes normal text.
                let ends_title = text == "\n" && line.heading > 0 && end.ends_line();
                for l in start.line()..=end.line() {
                    let heading = if ends_title && l == end.line() { 0 } else { line.heading };
                    e.apply_line(l, LineStyle { heading, ..line });
                }
                if ends_title {
                    e.typing.take();
                }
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
                    e.continue_line(line);
                }
                e.fix_markers();
                e.fix_line();
            });
            e.show_bar();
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
        self.tools.status.set_label(text);
        self.tools.status.set_tooltip_text(Some(text));
        self.tools.status.set_visible(!text.is_empty());
    }

    /// Attends the commands with a key.
    pub fn run(&self, command: Command) -> bool {
        if !self.bar.is_visible() {
            return false;
        }
        let flag = match command {
            Command::Bold => 0,
            Command::Italic => 1,
            Command::Underline => 2,
            Command::InsertLink => {
                self.tools.link.popup();
                return true;
            }
            _ => return false,
        };
        if let Some(e) = self.tools.active() {
            let on = !*FLAGS[flag].1(&mut e.typing.borrow_mut());
            e.change(&Change::Flag(flag, on));
        }
        true
    }

    // --- Styles -----------------------------------------------------------------------------

    /// Changes the style of the selection, or of what is typed next.
    fn change(&self, change: &Change) {
        {
            let mut typing = self.typing.borrow_mut();
            match change {
                Change::Flag(i, on) => *FLAGS[*i].1(&mut typing) = *on,
                Change::Size(size) => typing.size = *size,
                Change::Color(c) => typing.color = c.clone(),
                Change::Highlight(c) => typing.highlight = c.clone(),
            }
        }
        if let Some((start, mut end)) = self.buffer.selection_bounds() {
            // The line break stays out, as in `line_bounds`.
            if end.starts_line() {
                end.backward_char();
            }
            // Only what changes: the selection can have several styles.
            let (old, new) = match change {
                Change::Flag(i, on) => (FLAGS[*i].0, on.then(|| FLAGS[*i].0.to_string())),
                Change::Size(s) => {
                    (SIZE, (*s != Size::Normal).then(|| format!("{SIZE}{}", s.css())))
                }
                Change::Color(c) => (COLOR, c.as_ref().map(|c| format!("{COLOR}{c}"))),
                Change::Highlight(c) => (HIGHLIGHT, c.as_ref().map(|c| format!("{HIGHLIGHT}{c}"))),
            };
            for t in self.tags(|n| n.starts_with(old)) {
                self.buffer.remove_tag(&t, &start, &end);
            }
            if let Some(t) = new.and_then(|n| self.style_tag(&n)) {
                self.buffer.apply_tag(&t, &start, &end);
            }
            self.touched();
        }
        self.show_bar();
        self.focus();
    }

    /// Gives the focus back to the text, unless a menu of the bar is still open.
    fn focus(&self) {
        let window = self.view.root().and_then(|r| r.focus());
        if window.is_none_or(|w| w.ancestor(gtk::Popover::static_type()).is_none()) {
            self.view.grab_focus();
        }
    }

    /// The tag with this name; those with a value are created the first time.
    fn style_tag(&self, name: &str) -> Option<gtk::TextTag> {
        let table = self.buffer.tag_table();
        if let Some(t) = table.lookup(name) {
            return Some(t);
        }
        let tag = gtk::TextTag::builder().name(name);
        let tag = if let Some(css) = name.strip_prefix(SIZE) {
            tag.scale(Size::ALL.into_iter().find(|s| s.css() == css)?.scale())
        } else if let Some(color) = name.strip_prefix(COLOR) {
            tag.foreground(color)
        } else {
            // With a dark theme the letters would be light too.
            tag.background(name.strip_prefix(HIGHLIGHT)?).foreground("#1e1e1e")
        };
        let tag = tag.build();
        table.add(&tag);
        if name.starts_with(HIGHLIGHT) {
            // Below the colours of the letters.
            let first = self.tags(|n| n.starts_with(COLOR)).iter().map(|t| t.priority()).min();
            if let Some(p) = first {
                tag.set_priority(p);
            }
        }
        Some(tag)
    }

    fn is_style(name: &str) -> bool {
        FLAGS.iter().any(|(n, _)| *n == name)
            || [SIZE, COLOR, HIGHLIGHT].iter().any(|p| name.starts_with(p))
    }

    /// Gives a piece of text exactly this style. Its links stay.
    fn apply_style(&self, style: &Style, start: &gtk::TextIter, end: &gtk::TextIter) {
        for t in self.tags(Self::is_style) {
            self.buffer.remove_tag(&t, start, end);
        }
        let mut names: Vec<String> = Vec::new();
        for (name, flag) in FLAGS {
            if *flag(&mut style.clone()) {
                names.push(name.into());
            }
        }
        if style.size != Size::Normal {
            names.push(format!("{SIZE}{}", style.size.css()));
        }
        names.extend(style.color.iter().map(|c| format!("{COLOR}{c}")));
        names.extend(style.highlight.iter().map(|c| format!("{HIGHLIGHT}{c}")));
        for t in names.iter().filter_map(|n| self.style_tag(n)) {
            self.buffer.apply_tag(&t, start, end);
        }
    }

    fn style_at(&self, at: &gtk::TextIter) -> Style {
        let mut style = Style::default();
        for name in at.tags().iter().filter_map(|t| t.name()) {
            if let Some((_, flag)) = FLAGS.iter().find(|(n, _)| *n == name) {
                *flag(&mut style) = true;
            } else if let Some(css) = name.strip_prefix(SIZE) {
                style.size = Size::ALL.into_iter().find(|s| s.css() == css).unwrap_or_default();
            } else if let Some(c) = name.strip_prefix(COLOR) {
                style.color = Some(c.into());
            } else if let Some(c) = name.strip_prefix(HIGHLIGHT) {
                style.highlight = Some(c.into());
            } else if let Some(url) = name.strip_prefix(LINK) {
                style.link = Some(url.into());
            }
        }
        style
    }

    /// Changes of tags do not count as changes of the text: this makes the draft be saved.
    fn touched(&self) {
        self.buffer.emit_by_name::<()>("changed", &[]);
    }

    fn clear(&self) {
        let (start, end) = self.selected_or_all();
        let (first, last) = (start.line(), end.line());
        for t in self.tags(|n| Self::is_style(n) || n.starts_with(LINK)) {
            self.buffer.remove_tag(&t, &start, &end);
        }
        self.typing.take();
        self.set_list_between(None, first, last);
        for line in first..=last {
            self.apply_line(line, LineStyle::default());
        }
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
        // A link is not continued by typing after it.
        let style = if self.marker_at(&at).is_some() {
            Style::default()
        } else {
            Style { link: None, ..self.style_at(&at) }
        };
        self.typing.replace(style);
        self.show_bar();
    }

    /// Updates the buttons, if they are about this text.
    fn show_bar(&self) {
        if self.tools.active().is_none_or(|e| !std::ptr::eq(&*e, self)) {
            return;
        }
        let (at, _) = self.selected();
        let line = at.line();
        self.tools.show(&self.typing.borrow(), self.line_style(line), self.list_of(line));
    }

    /// The selection, or the cursor twice.
    fn selected(&self) -> (gtk::TextIter, gtk::TextIter) {
        self.buffer.selection_bounds().unwrap_or_else(|| {
            let i = self.buffer.iter_at_mark(&self.buffer.get_insert());
            (i, i)
        })
    }

    // --- Lines ------------------------------------------------------------------------------

    /// Formatting of the line that `at` is in, from its tags.
    fn tagged_line(&self, at: &gtk::TextIter) -> LineStyle {
        LineStyle {
            align: match (self.has(CENTER, at), self.has(RIGHT, at)) {
                (true, _) => Align::Center,
                (_, true) => Align::Right,
                _ => Align::Left,
            },
            heading: HEADINGS.iter().position(|h| self.has(h, at)).map_or(0, |i| i as u8 + 1),
            quote: self.has(QUOTE, at),
        }
    }

    fn line_style(&self, line: i32) -> LineStyle {
        let at = self.line_start(line);
        if at.is_end() { self.last_line.get() } else { self.tagged_line(&at) }
    }

    /// The text of a line, or its line break if it is empty. A tag that covered both would end in
    /// the next line, and GTK can then draw other lines with it.
    fn line_bounds(&self, line: i32) -> (gtk::TextIter, gtk::TextIter) {
        let start = self.line_start(line);
        let mut end = start;
        if end.ends_line() {
            end.forward_line();
        } else {
            end.forward_to_line_end();
        }
        (start, end)
    }

    fn apply_line(&self, line: i32, style: LineStyle) {
        let (start, end) = self.line_bounds(line);
        let mut next = start;
        next.forward_line();
        for name in HEADINGS.into_iter().chain([CENTER, RIGHT, QUOTE]) {
            self.buffer.remove_tag_by_name(name, &start, &next);
        }
        let heading = usize::from(style.heading).checked_sub(1).and_then(|i| HEADINGS.get(i));
        let align = match style.align {
            Align::Left => None,
            Align::Center => Some(&CENTER),
            Align::Right => Some(&RIGHT),
        };
        for name in heading.into_iter().chain(align).chain(style.quote.then_some(&QUOTE)) {
            self.buffer.apply_tag_by_name(name, &start, &end);
        }
        if line == self.buffer.line_count() - 1 {
            self.last_line.set(style);
        }
    }

    /// Changes the formatting of the selected lines.
    fn change_lines(&self, change: impl Fn(&mut LineStyle)) {
        let (start, end) = self.selected();
        for line in start.line()..=end.line() {
            let mut style = self.line_style(line);
            change(&mut style);
            self.apply_line(line, style);
        }
        self.touched();
        self.show_bar();
        self.focus();
    }

    /// After joining two lines, the formatting of the first one is that of both.
    fn fix_line(&self) {
        let line = self.buffer.iter_at_mark(&self.buffer.get_insert()).line();
        let last = self.buffer.line_count() - 1;
        let kept = self.emptied.take().filter(|_| self.line_start(line).ends_line());
        self.apply_line(line, kept.unwrap_or_else(|| self.line_style(line)));
        self.last_line.set(self.line_style(last));
    }

    /// After Enter in `line`: what the next one is like.
    fn continue_line(&self, line: i32) {
        if self.list_of(line).is_some() {
            return self.continue_list(line);
        }
        let mut next = self.line_start(line + 1);
        if !next.ends_line() {
            return;
        }
        let mut start = self.line_start(line);
        let mut style = self.line_style(line);
        if start.ends_line() && style.quote {
            // An empty line ends the quote.
            self.buffer.delete(&mut start, &mut next);
            style.quote = false;
            self.apply_line(line, style);
        }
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
        self.show_bar();
        self.focus();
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
        let style = self.line_style(line);
        let mut at = self.line_start(line);
        let start = at.offset();
        self.buffer.insert(&mut at, &kind.marker(n));
        let start = self.buffer.iter_at_offset(start);
        self.apply_style(&Style::default(), &start, &at);
        let name = if kind == ListKind::Bullet { BULLET } else { NUMBER };
        self.buffer.apply_tag_by_name(name, &start, &at);
        self.apply_line(line, style);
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
        match InlineImage::new(data, self.cell.is_some()) {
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
        self.deleted.take();
        self.buffer.begin_irreversible_action();
        self.buffer.insert_paintable(at, image);
        self.buffer.end_irreversible_action();
    }
}

// GTK needs a screen and a single thread: a single test, skipped where there is no screen (run it
// with `xvfb-run cargo test`).
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::table::Operation;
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

    /// Lets pending work run, like putting things back after an undo.
    fn settle() {
        let context = glib::MainContext::default();
        while context.iteration(false) {}
    }

    fn table(e: &Editor) -> Rc<TableView> {
        let widgets = e.widgets.borrow();
        let last = widgets.iter().rev().find(|(a, _)| !a.is_deleted());
        match last {
            Some((_, Widget::Table(t))) => t.clone(),
            _ => panic!("no table"),
        }
    }

    fn styles_and_lines() {
        // Size and colours, for what is typed next and for the selection.
        let e = editor();
        type_text(&e, "a");
        e.change(&Change::Color(Some("#c01c28".into())));
        e.change(&Change::Size(Size::Large));
        type_text(&e, "b");
        let b = "<span style=\"color:#c01c28;font-size:x-large\">b</span>";
        assert_eq!(html(&e), format!("<div>a{b}</div>"));
        select(&e, 0, 2);
        e.change(&Change::Size(Size::Normal));
        e.change(&Change::Color(None));
        assert_eq!(e.content().html, None);
        e.change(&Change::Highlight(Some("#f9f06b".into())));
        e.change(&Change::Flag(4, true));
        assert!(html(&e).contains("<code><span style=\"background-color:#f9f06b\">ab"));

        // A title: the line after it is normal. Alignment goes on.
        let e = editor();
        e.change_lines(|l| (l.heading, l.align) = (1, Align::Center));
        type_text(&e, "Hola\nque");
        assert_eq!(
            html(&e),
            "<h1 style=\"margin:0;text-align:center\">Hola</h1>\
             <div style=\"text-align:center\">que</div>"
        );
        // The signature below does not change.
        let e = editor();
        e.set_signature(Some(&Piece::new("Ana", None, &[])), SignaturePlace::Start);
        e.buffer.place_cursor(&e.buffer.start_iter());
        type_text(&e, "Hola");
        e.change_lines(|l| l.heading = 1);
        for step in ["\n", "a", "\n"] {
            type_text(&e, step);
            let headings = (0..e.buffer.line_count()).filter(|l| e.line_style(*l).heading > 0);
            assert_eq!(headings.collect::<Vec<_>>(), [0], "{step:?}");
        }
        e.change_lines(|l| l.quote = true);
        for step in ["b", "\n", "\n"] {
            type_text(&e, step);
            let headings = (0..e.buffer.line_count()).filter(|l| e.line_style(*l).heading > 0);
            assert_eq!(headings.collect::<Vec<_>>(), [0], "{step:?}");
        }
        e.insert_table(2, 2);
        assert_eq!(e.content().text.matches("-- \nAna").count(), 1);
        assert_eq!(html(&e).matches("<h1").count(), 1, "{}", html(&e));
        let e = editor();
        e.change_lines(|l| (l.heading, l.align) = (1, Align::Center));
        type_text(&e, "Hola\nque");
        // Joining lines: the first one wins.
        cursor_to(&e, 1, 0);
        e.view.emit_backspace();
        assert_eq!(html(&e), "<h1 style=\"margin:0;text-align:center\">Holaque</h1>");

        // Without its text, the line is still a title.
        cursor_to(&e, 0, 7);
        type_text(&e, "\nfin");
        select(&e, 0, 7);
        e.view.emit_backspace();
        type_text(&e, "Otra");
        assert!(html(&e).starts_with("<h1 style=\"margin:0;text-align:center\">Otra</h1><div"));

        // A quote goes on with Enter and ends in an empty line. It can have lists.
        let e = editor();
        type_text(&e, "antes\n");
        e.change_lines(|l| l.quote = true);
        type_text(&e, "uno\ndos\n\nfin");
        assert_eq!(e.content().text, "antes\n> uno\n> dos\nfin");
        cursor_to(&e, 1, 0);
        e.set_list(Some(ListKind::Bullet));
        assert_eq!(e.content().text, "antes\n> • uno\n> dos\nfin");
        // Text in the middle or at the start of a quoted line is part of it.
        cursor_to(&e, 2, 0);
        type_text(&e, "x");
        cursor_to(&e, 2, 2);
        type_text(&e, "\ny");
        assert_eq!(e.content().text, "antes\n> • uno\n> xd\n> yos\nfin");
        // Saved and opened again it is the same.
        let c = e.content();
        let again = editor();
        again.load(&c.text, c.html.as_deref(), &[]);
        assert_eq!((again.content().text, again.content().html), (c.text, c.html));
        select(&e, 0, e.buffer.char_count());
        e.clear();
        assert_eq!(e.content().html, None);
        assert_eq!(e.content().text, "antes\nuno\nxd\nyos\nfin");
    }

    fn tables() {
        let e = editor();
        type_text(&e, "Precios:");
        e.insert_table(2, 2);
        // It has a line of its own, and there is another one after it.
        assert_eq!(e.buffer.line_count(), 3);
        let t = table(&e);
        for (r, c, text) in [(0, 0, "Cosa"), (0, 1, "Precio"), (1, 0, "Pan"), (1, 1, "1 €")] {
            type_text(&t.cell(r, c).unwrap(), text);
        }
        type_text(&e, "Fin");
        assert_eq!(
            e.content().text,
            "Precios:\n| Cosa | Precio |\n|------|--------|\n| Pan  | 1 €    |\nFin"
        );
        // The bar changes the cell in use.
        let cell = t.cell(1, 1).unwrap();
        cell.activate();
        select(&cell, 0, 3);
        assert!(e.run(Command::Bold));
        cell.change_lines(|l| l.align = Align::Right);
        assert!(html(&e).contains("<div style=\"text-align:right\"><b>1 €</b></div>"));
        cell.insert_image("a.png".into(), "image/png".into(), png());
        assert_eq!(e.content().images.len(), 1);
        assert!(e.content().html.unwrap().contains("width=\"160\""));
        // Neither tables nor lines go inside another one.
        cell.insert_rule();
        cell.insert_table(1, 1);
        assert!(cell.widgets.borrow().is_empty());

        let shape = || {
            let (table, _) = table(&e).read();
            (table.rows.len(), table.columns(), table.header)
        };
        for (operation, expected) in [
            (Operation::RowAbove, (3, 2, true)),
            (Operation::RowBelow, (4, 2, true)),
            (Operation::ColumnBefore, (4, 3, true)),
            (Operation::ColumnAfter, (4, 4, true)),
            (Operation::Header, (4, 4, false)),
        ] {
            t.run(operation, 1, 1);
            assert_eq!(shape(), expected, "{operation:?}");
        }
        assert_eq!(e.content().images.len(), 1);
        // What was written stays through all of it, and through a draft.
        let c = e.content();
        assert!(c.text.contains("Cosa") && c.text.contains("1 €"), "{}", c.text);
        let again = editor();
        assert!(again.load(&c.text, c.html.as_deref(), &c.images).is_empty());
        assert_eq!((again.content().text, again.content().html), (c.text, c.html));
        t.run(Operation::DeleteRow, 1, 1);
        t.run(Operation::DeleteColumn, 1, 1);
        assert_eq!(shape(), (3, 3, false));
        t.run(Operation::Delete, 0, 0);
        assert_eq!(e.content().text, "Precios:\n\nFin");
        settle();
    }

    fn undo_brings_things_back() {
        let e = editor();
        type_text(&e, "Tabla");
        e.insert_table(1, 2);
        type_text(&table(&e).cell(0, 0).unwrap(), "dato");
        e.insert_rule();
        e.insert_image("a.png".into(), "image/png".into(), png());
        let before = e.content();
        select(&e, 2, e.buffer.char_count());
        e.view.emit_backspace();
        assert_eq!(e.content().text, "Ta");
        settle();
        // What is typed later is undone first.
        type_text(&e, "x");
        assert!(!e.undelete());
        e.buffer.undo();
        assert_eq!(e.content().text, "Ta");
        assert!(e.undelete() && !e.undelete());
        let c = e.content();
        assert_eq!((c.text, c.html, c.images), (before.text, before.html, before.images));
    }

    fn pieces() {
        let piece = |html: &str| Piece::new("", Some(html), &[]);
        let e = editor();
        type_text(&e, "Hola , adiós");
        // A few words continue the line.
        cursor_to(&e, 0, 5);
        e.insert(&piece("<b>Ana</b>"));
        assert_eq!(html(&e), "<div>Hola <b>Ana</b>, adiós</div>");
        // Several lines, or a table, are apart from it.
        e.insert(&piece("<ul><li>uno</li><li>dos</li></ul>"));
        assert_eq!(e.content().text, "Hola Ana\n• uno\n• dos\n, adiós");
        cursor_to(&e, 3, 7);
        e.insert(&piece("<table><tr><td>x</td></tr></table>"));
        type_text(&e, "fin");
        assert_eq!(e.content().text, "Hola Ana\n• uno\n• dos\n, adiós\n| x |\nfin");
        // From the selection, and back. Part of a line does not have its formatting.
        select(&e, 0, 4);
        assert_eq!(e.selection().unwrap().rich, RichText::from_plain("Hola"));
        select(&e, 0, e.buffer.char_count());
        let all = e.selection().unwrap();
        assert_eq!(all.rich.to_plain(), e.content().text);
        let again = editor();
        again.insert(&all);
        assert_eq!(again.content().html, e.content().html);
        // In a cell, a table is left as text.
        e.insert_table(1, 1);
        let cell = table(&e).cell(0, 0).unwrap();
        cell.insert(&all);
        assert!(cell.content().text.contains("| x |") && cell.widgets.borrow().is_empty());
        let plain = Editor::attach(&gtk::TextView::new(), ComposeFormat::Plain);
        plain.insert(&all);
        assert_eq!(plain.content().text, all.rich.to_plain());
        settle();
    }

    fn signatures() {
        let ana =
            Piece::new("", Some("<div><b>Ana</b></div><table><tr><td>T</td></tr></table>"), &[]);
        let luis = Piece::new("Luis\nTel. 600", None, &[]);
        let e = editor();
        e.load("\n\nAna escribió:\n> hola", None, &[]);
        e.set_signature(Some(&ana), SignaturePlace::Start);
        assert_eq!(e.content().text, "\n\n-- \nAna\n| T |\n\nAna escribió:\n> hola");
        e.buffer.place_cursor(&e.buffer.start_iter());
        type_text(&e, "Texto\nmás");
        // Typing next to it does not make the text part of it.
        cursor_to(&e, 3, 0);
        type_text(&e, "x\n");
        e.set_signature(Some(&luis), SignaturePlace::AboveQuote);
        let after = "\n\nAna escribió:\n> hola";
        assert_eq!(e.content().text, format!("Texto\nmás\n\nx\n-- \nLuis\nTel. 600{after}"));
        assert_eq!(
            e.piece_without_signature().rich.to_plain(),
            format!("Texto\nmás\n\nx\n{after}")
        );
        e.set_signature(None, SignaturePlace::AboveQuote);
        assert_eq!(e.content().text, format!("Texto\nmás\n\nx\n{after}"));
        cursor_to(&e, 4, 0);
        type_text(&e, "y");
        e.set_signature(Some(&ana), SignaturePlace::AboveQuote);
        let signed = format!("Texto\nmás\n\nx\ny\n-- \nAna\n| T |{after}");
        assert_eq!(e.content().text, signed);

        // In a draft it is found again.
        let c = e.content();
        let draft = editor();
        draft.load(&c.text, c.html.as_deref(), &[]);
        assert_eq!(draft.find_signature(&[luis.clone(), ana.clone()]), Some(1));
        draft.set_signature(Some(&luis), SignaturePlace::AboveQuote);
        assert_eq!(draft.content().text, signed.replace("Ana\n| T |", "Luis\nTel. 600"));
        // Without one, it goes above the quote.
        let draft = editor();
        draft.load("Hola\n\nAna escribió:\n> hola", None, &[]);
        assert_eq!(draft.find_signature(std::slice::from_ref(&luis)), None);
        draft.set_signature(Some(&luis), SignaturePlace::AboveQuote);
        assert_eq!(draft.content().text, "Hola\n\n-- \nLuis\nTel. 600\n\nAna escribió:\n> hola");
        // In plain text too.
        let plain = Editor::attach(&gtk::TextView::new(), ComposeFormat::Plain);
        type_text(&plain, "Hola");
        plain.set_signature(Some(&ana), SignaturePlace::End);
        assert_eq!(plain.content().text, "Hola\n\n-- \nAna\n| T |");
        assert_eq!(plain.find_signature(&[luis, ana]), Some(1));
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
        assert!(e.tools.flags[0].is_active());
        type_text(&e, "x");
        cursor_to(&e, 0, 2);
        assert!(!e.tools.flags[0].is_active());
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
        assert!(e.tools.status.is_visible() && e.content().images.is_empty());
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
        let sign = |t| Piece::new(t, None, &[]);
        e.set_signature(Some(&sign("Ana")), SignaturePlace::End);
        e.set_signature(Some(&sign("Luis")), SignaturePlace::End);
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

        styles_and_lines();
        tables();
        undo_brings_things_back();
        pieces();
        signatures();

        // In plain text, the image goes as an attachment.
        let e = Editor::attach(&gtk::TextView::new(), ComposeFormat::Plain);
        let rest = e.load(&c.text, c.html.as_deref(), &c.images);
        assert_eq!((rest.len(), &rest[0].content_id), (1, &None));
        assert!(!e.run(Command::Bold));
        assert_eq!((e.content().text, e.content().html), (c.text, None));
    }
}
