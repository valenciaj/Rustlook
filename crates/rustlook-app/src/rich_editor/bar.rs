// SPDX-License-Identifier: GPL-3.0-or-later
//! Formatting bar of the editor. It works on the text that had the focus last: the message or a
//! cell of one of its tables.

use super::table::Operation;
use super::{Change, Editor, FLAGS};
use crate::attachments::{mime_type, pick_paths};
use crate::icons;
use crate::shortcuts::{self, Command};
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use rustlook_core::rich::{Align, LineStyle, ListKind, Size, Style};
use rustlook_i18n::{msg, tr, trf};
use std::cell::RefCell;
use std::rc::{Rc, Weak};

const COLORS: [(&str, &str); 7] = [
    (msg!("Red"), "#c01c28"),
    (msg!("Orange"), "#c64600"),
    (msg!("Green"), "#26a269"),
    (msg!("Blue"), "#1c71d8"),
    (msg!("Purple"), "#813d9c"),
    (msg!("Brown"), "#865e3c"),
    (msg!("Grey"), "#77767b"),
];
const HIGHLIGHTS: [(&str, &str); 7] = [
    (msg!("Red"), "#f8b4b4"),
    (msg!("Orange"), "#ffbe6f"),
    (msg!("Green"), "#8ff0a4"),
    (msg!("Blue"), "#99c1f1"),
    (msg!("Purple"), "#dcb4e6"),
    (msg!("Yellow"), "#f9f06b"),
    (msg!("Grey"), "#deddda"),
];
const ALIGN_ICONS: [&str; 3] = [
    "format-justify-left-symbolic",
    "format-justify-center-symbolic",
    "format-justify-right-symbolic",
];
/// Biggest table that can be chosen when inserting it; it can grow later.
const PICK: (usize, usize) = (6, 6);

pub struct Bar {
    pub widget: gtk::Box,
    /// In the order of [`FLAGS`].
    pub(super) flags: [gtk::ToggleButton; 5],
    bullets: gtk::ToggleButton,
    numbers: gtk::ToggleButton,
    quote: gtk::ToggleButton,
    headings: Vec<gtk::ToggleButton>,
    sizes: Vec<gtk::ToggleButton>,
    aligns: Vec<gtk::ToggleButton>,
    text: gtk::MenuButton,
    align: gtk::MenuButton,
    pub(super) link: gtk::MenuButton,
    table: gtk::MenuButton,
    pub(super) status: gtk::Label,
    pub(super) active: RefCell<Weak<Editor>>,
}

fn toggle(icon: &str) -> gtk::ToggleButton {
    gtk::ToggleButton::builder().icon_name(icon).focus_on_click(false).build()
}

fn text_toggle(label: &str) -> gtk::ToggleButton {
    gtk::ToggleButton::builder().label(label).focus_on_click(false).build()
}

fn heading_label(text: &str) -> gtk::Label {
    gtk::Label::builder().label(text).xalign(0.0).css_classes(["caption-heading"]).build()
}

/// Small square of a colour.
fn swatch(color: &str) -> gtk::Image {
    const SIDE: i32 = 16;
    let c = gdk::RGBA::parse(color).unwrap_or(gdk::RGBA::BLACK);
    let pixel = [c.red(), c.green(), c.blue(), 1.0].map(|v| (v * 255.0).round() as u8);
    let data = glib::Bytes::from_owned(pixel.repeat((SIDE * SIDE) as usize));
    let format = gdk::MemoryFormat::R8g8b8a8;
    let texture = gdk::MemoryTexture::new(SIDE, SIDE, format, &data, SIDE as usize * 4);
    gtk::Image::from_paintable(Some(&texture))
}

impl Bar {
    pub fn new(visible: bool) -> Rc<Self> {
        let flags = [
            toggle("format-text-bold-symbolic"),
            toggle("format-text-italic-symbolic"),
            toggle("format-text-underline-symbolic"),
            toggle("format-text-strikethrough-symbolic"),
            text_toggle(tr("Monospace")),
        ];
        shortcuts::tooltip(&flags[0], tr("Bold"), Command::Bold);
        shortcuts::tooltip(&flags[1], tr("Italic"), Command::Italic);
        shortcuts::tooltip(&flags[2], tr("Underline"), Command::Underline);
        flags[3].set_tooltip_text(Some(tr("Strikethrough")));
        let bullets = toggle("view-list-bullet-symbolic");
        bullets.set_tooltip_text(Some(tr("Bulleted list")));
        let numbers = toggle("view-list-ordered-symbolic");
        numbers.set_tooltip_text(Some(tr("Numbered list")));
        let quote = toggle("format-indent-more-symbolic");
        quote.set_tooltip_text(Some(tr("Quote")));
        let text = gtk::MenuButton::builder()
            .icon_name("format-text-rich-symbolic")
            .tooltip_text(tr("Style, size and colour"))
            .build();
        let align = gtk::MenuButton::builder()
            .icon_name(ALIGN_ICONS[0])
            .tooltip_text(tr("Alignment"))
            .build();
        let link = gtk::MenuButton::builder().icon_name("insert-link-symbolic").build();
        shortcuts::tooltip(&link, tr("Insert link"), Command::InsertLink);
        let image = gtk::Button::builder()
            .icon_name("insert-image-symbolic")
            .tooltip_text(tr("Insert image"))
            .build();
        let table = gtk::MenuButton::builder()
            .icon_name("view-grid-symbolic")
            .tooltip_text(tr("Table"))
            .build();
        let rule = gtk::Button::builder()
            .icon_name("list-remove-symbolic")
            .tooltip_text(tr("Insert horizontal line"))
            .focus_on_click(false)
            .build();
        let clear = gtk::Button::builder()
            .icon_name("edit-clear-all-symbolic")
            .tooltip_text(tr("Clear formatting"))
            .focus_on_click(false)
            .build();

        let tools = gtk::Box::builder().css_classes(["toolbar"]).build();
        let separator = || gtk::Separator::new(gtk::Orientation::Vertical);
        for t in &flags[..4] {
            tools.append(t);
        }
        tools.append(&text);
        tools.append(&separator());
        tools.append(&bullets);
        tools.append(&numbers);
        tools.append(&quote);
        tools.append(&align);
        tools.append(&separator());
        tools.append(&link);
        tools.append(&image);
        tools.append(&table);
        tools.append(&rule);
        tools.append(&separator());
        tools.append(&clear);
        let status = gtk::Label::builder()
            .css_classes(["error"])
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .margin_start(6)
            .visible(false)
            .build();
        let widget =
            gtk::Box::builder().orientation(gtk::Orientation::Vertical).visible(visible).build();
        // In a narrow window it is scrolled, instead of making the window wider.
        widget.append(
            &gtk::ScrolledWindow::builder()
                .child(&tools)
                .vscrollbar_policy(gtk::PolicyType::Never)
                .propagate_natural_width(true)
                .build(),
        );
        widget.append(&status);

        let names = [tr("Normal"), tr("Title"), tr("Heading"), tr("Subheading")];
        let sizes = [tr("Small"), tr("Normal"), tr("Large"), tr("Huge")];
        let bar = Rc::new(Self {
            widget,
            flags,
            bullets,
            numbers,
            quote,
            headings: names.map(text_toggle).into(),
            sizes: sizes.map(text_toggle).into(),
            aligns: ALIGN_ICONS.map(toggle).into(),
            text,
            align,
            link,
            table,
            status,
            active: RefCell::default(),
        });
        for (t, name) in bar.aligns.iter().zip([tr("Left"), tr("Centre"), tr("Right")]) {
            t.set_tooltip_text(Some(name));
        }
        bar.connect(&image, &rule, &clear);
        bar.build_text_menu();
        bar.build_align_menu();
        bar
    }

    pub(super) fn active(&self) -> Option<Rc<Editor>> {
        self.active.borrow().upgrade()
    }

    /// Runs `f` with the text in use.
    fn with(self: &Rc<Self>, f: impl Fn(&Rc<Editor>) + 'static) -> impl Fn() + 'static {
        let bar = Rc::downgrade(self);
        move || {
            if let Some(e) = bar.upgrade().and_then(|b| b.active()) {
                f(&e);
            }
        }
    }

    /// Calls `f` when `button` is clicked, with whether it is now on. "clicked" and not
    /// "toggled": moving the cursor also changes the buttons.
    fn on_toggle(self: &Rc<Self>, b: &gtk::ToggleButton, f: impl Fn(&Rc<Editor>, bool) + 'static) {
        let bar = Rc::downgrade(self);
        b.connect_clicked(move |b| {
            if let Some(e) = bar.upgrade().and_then(|b| b.active()) {
                f(&e, b.is_active());
            }
        });
    }

    fn connect(self: &Rc<Self>, image: &gtk::Button, rule: &gtk::Button, clear: &gtk::Button) {
        for (i, t) in self.flags.iter().enumerate() {
            self.on_toggle(t, move |e, on| e.change(&Change::Flag(i, on)));
        }
        self.on_toggle(&self.bullets, |e, on| e.set_list(on.then_some(ListKind::Bullet)));
        self.on_toggle(&self.numbers, |e, on| e.set_list(on.then_some(ListKind::Numbered)));
        self.on_toggle(&self.quote, |e, on| e.change_lines(|l| l.quote = on));
        for (i, t) in self.headings.iter().enumerate() {
            self.on_toggle(t, move |e, on| e.change_lines(|l| l.heading = i as u8 * u8::from(on)));
        }
        for (t, size) in self.sizes.iter().zip(Size::ALL) {
            self.on_toggle(t, move |e, on| {
                e.change(&Change::Size(if on { size } else { Size::Normal }))
            });
        }
        for (t, align) in self.aligns.iter().zip(Align::ALL) {
            self.on_toggle(t, move |e, _| e.change_lines(|l| l.align = align));
        }
        let run = self.with(|e| e.insert_rule());
        rule.connect_clicked(move |_| run());
        let run = self.with(|e| e.clear());
        clear.connect_clicked(move |_| run());

        let bar = Rc::downgrade(self);
        image.connect_clicked(move |b| {
            let Some(e) = bar.upgrade().and_then(|b| b.active()) else { return };
            let e = Rc::downgrade(&e);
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

        // Their content depends on where the cursor is.
        self.popover(&self.link, |e, p| p.set_child(Some(&e.link_form(p))));
        self.popover(&self.table, |e, p| {
            if e.cell.is_some() {
                p.add_css_class("menu");
                p.set_child(Some(&cell_menu(e, p)));
            } else {
                p.remove_css_class("menu");
                p.set_child(Some(&size_picker(e, p)));
            }
        });
    }

    /// Popover of a button, which gives the focus back to the text.
    fn popover(
        self: &Rc<Self>,
        button: &gtk::MenuButton,
        show: impl Fn(&Rc<Editor>, &gtk::Popover) + 'static,
    ) -> gtk::Popover {
        let popover = gtk::Popover::new();
        button.set_popover(Some(&popover));
        let bar = Rc::downgrade(self);
        popover.connect_show(move |p| {
            if let Some(e) = bar.upgrade().and_then(|b| b.active()) {
                show(&e, p);
            }
        });
        let focus = self.with(|e| {
            e.view.grab_focus();
        });
        popover.connect_closed(move |_| focus());
        popover
    }

    fn build_text_menu(self: &Rc<Self>) {
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(6)
            .margin_end(6)
            .build();
        let linked = |buttons: &[gtk::ToggleButton]| {
            let b = gtk::Box::builder().css_classes(["linked"]).homogeneous(true).build();
            for t in buttons {
                b.append(t);
            }
            b
        };
        content.append(&heading_label(tr("Style")));
        content.append(&linked(&self.headings));
        content.append(&heading_label(tr("Size")));
        content.append(&linked(&self.sizes));
        content.append(&self.flags[4]);
        content.append(&heading_label(tr("Text colour")));
        content.append(&self.palette(&COLORS, tr("Automatic"), Change::Color));
        content.append(&heading_label(tr("Highlight")));
        content.append(&self.palette(&HIGHLIGHTS, tr("No highlight"), Change::Highlight));
        self.popover(&self.text, |_, _| {}).set_child(Some(&content));
    }

    /// Row of colours, with a button to remove it and another one to choose any.
    fn palette(
        self: &Rc<Self>,
        colors: &[(&'static str, &'static str)],
        none: &str,
        change: fn(Option<String>) -> Change,
    ) -> gtk::Box {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        let add = |child: &gtk::Image, name: &str| {
            let b = gtk::Button::builder()
                .child(child)
                .tooltip_text(name)
                .css_classes(["flat"])
                .focus_on_click(false)
                .build();
            row.append(&b);
            b
        };
        let run = self.with(move |e| e.change(&change(None)));
        add(&gtk::Image::from_icon_name("edit-clear-symbolic"), none)
            .connect_clicked(move |_| run());
        for &(name, color) in colors {
            let run = self.with(move |e| e.change(&change(Some(color.into()))));
            add(&swatch(color), tr(name)).connect_clicked(move |_| run());
        }
        let bar = Rc::downgrade(self);
        let other = add(&gtk::Image::from_icon_name("color-select-symbolic"), tr("Other colour…"));
        other.connect_clicked(move |b| {
            let Some(bar) = bar.upgrade() else { return };
            let window = b.root().and_downcast::<gtk::Window>();
            bar.text.popdown();
            let dialog = gtk::ColorDialog::builder().with_alpha(false).build();
            let bar = Rc::downgrade(&bar);
            dialog.choose_rgba(window.as_ref(), None, gio::Cancellable::NONE, move |c| {
                // An error means that it was closed without choosing.
                if let (Ok(c), Some(e)) = (c, bar.upgrade().and_then(|b| b.active())) {
                    let [r, g, b] =
                        [c.red(), c.green(), c.blue()].map(|v| (v * 255.0).round() as u8);
                    e.change(&change(Some(format!("#{r:02x}{g:02x}{b:02x}"))));
                }
            });
        });
        row
    }

    fn build_align_menu(self: &Rc<Self>) {
        let row = gtk::Box::builder().css_classes(["linked"]).build();
        for t in &self.aligns {
            row.append(t);
        }
        let popover = self.popover(&self.align, |_, _| {});
        popover.set_child(Some(&row));
        for t in &self.aligns {
            let p = popover.downgrade();
            t.connect_clicked(move |_| {
                if let Some(p) = p.upgrade() {
                    p.popdown();
                }
            });
        }
    }

    /// Shows the formatting of what is typed next.
    pub(super) fn show(&self, style: &Style, line: LineStyle, list: Option<ListKind>) {
        for (t, (_, flag)) in self.flags.iter().zip(FLAGS) {
            t.set_active(*flag(&mut style.clone()));
        }
        self.bullets.set_active(list == Some(ListKind::Bullet));
        self.numbers.set_active(list == Some(ListKind::Numbered));
        self.quote.set_active(line.quote);
        for (i, t) in self.headings.iter().enumerate() {
            t.set_active(i == usize::from(line.heading));
        }
        for (t, size) in self.sizes.iter().zip(Size::ALL) {
            t.set_active(size == style.size);
        }
        for ((t, align), icon) in self.aligns.iter().zip(Align::ALL).zip(ALIGN_ICONS) {
            t.set_active(align == line.align);
            if align == line.align {
                self.align.set_icon_name(icon);
            }
        }
    }
}

/// Grid to choose the size of a new table.
fn size_picker(e: &Rc<Editor>, popover: &gtk::Popover) -> gtk::Widget {
    let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let label = gtk::Label::new(Some(tr("Insert table")));
    content.append(&label);
    let grid = gtk::Grid::builder().row_spacing(2).column_spacing(2).build();
    let mut buttons = Vec::new();
    for row in 1..=PICK.0 {
        for column in 1..=PICK.1 {
            let size = trf!("{rows} × {columns}", rows = row, columns = column);
            let b = gtk::Button::builder()
                .width_request(26)
                .height_request(22)
                .css_classes(["rich-pick"])
                .build();
            b.update_property(&[gtk::accessible::Property::Label(&size)]);
            let (e, p) = (Rc::downgrade(e), popover.downgrade());
            b.connect_clicked(move |_| {
                if let Some(p) = p.upgrade() {
                    p.popdown();
                }
                if let Some(e) = e.upgrade() {
                    e.insert_table(row, column);
                }
            });
            grid.attach(&b, column as i32, row as i32, 1, 1);
            buttons.push((row, column, b, size));
        }
    }
    // The cells up to the one under the pointer, or with the focus, are highlighted.
    let buttons = Rc::new(buttons);
    for (row, column, b, size) in buttons.iter() {
        let (all, label, size) = (Rc::downgrade(&buttons), label.clone(), size.clone());
        let (row, column) = (*row, *column);
        let mark = Rc::new(move || {
            label.set_label(&size);
            for (r, c, b, _) in all.upgrade().iter().flat_map(|a| a.iter()) {
                if *r <= row && *c <= column {
                    b.add_css_class("suggested-action");
                } else {
                    b.remove_css_class("suggested-action");
                }
            }
        });
        let pointer = gtk::EventControllerMotion::new();
        let run = mark.clone();
        pointer.connect_enter(move |_, _, _| run());
        b.add_controller(pointer);
        b.connect_has_focus_notify(move |b| {
            if b.has_focus() {
                mark();
            }
        });
    }
    // They live as long as the grid does.
    grid.connect_destroy(move |_| {
        let _ = &buttons;
    });
    content.append(&grid);
    content.upcast()
}

/// What can be done with the table the cursor is in.
fn cell_menu(e: &Rc<Editor>, popover: &gtk::Popover) -> gtk::Widget {
    let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let header = e.in_header_table();
    let items = [
        ("go-up-symbolic", tr("Insert row above"), Operation::RowAbove),
        ("go-down-symbolic", tr("Insert row below"), Operation::RowBelow),
        ("go-previous-symbolic", tr("Insert column to the left"), Operation::ColumnBefore),
        ("go-next-symbolic", tr("Insert column to the right"), Operation::ColumnAfter),
        (
            "format-text-bold-symbolic",
            if header { tr("Remove header row") } else { tr("Use the first row as header") },
            Operation::Header,
        ),
        ("list-remove-symbolic", tr("Delete row"), Operation::DeleteRow),
        ("list-remove-symbolic", tr("Delete column"), Operation::DeleteColumn),
        ("user-trash-symbolic", tr("Delete table"), Operation::Delete),
    ];
    for (icon, label, operation) in items {
        let e = Rc::downgrade(e);
        list.append(&icons::menu_item(popover, &icons::content(icon, label), move |_| {
            if let Some(e) = e.upgrade() {
                e.table_operation(operation);
            }
        }));
    }
    list.upcast()
}
