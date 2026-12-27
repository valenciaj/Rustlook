// SPDX-License-Identifier: GPL-3.0-or-later
//! Tables inside the text. Each cell is an [`Editor`] of its own that shares the bar.

use super::Editor;
use adw::prelude::*;
use gtk::{gdk, glib};
use rustlook_core::AttachmentData;
use rustlook_core::rich::{Paragraph, RichText, Table};
use std::cell::{Cell, OnceCell, RefCell};
use std::rc::{Rc, Weak};

/// Narrowest a column gets.
const MIN_COLUMN: i32 = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    RowAbove,
    RowBelow,
    ColumnBefore,
    ColumnAfter,
    Header,
    DeleteRow,
    DeleteColumn,
    Delete,
}

/// Where a cell is.
pub struct Place {
    pub(super) table: Weak<TableView>,
    row: usize,
    column: usize,
}

pub struct TableView {
    pub(super) grid: gtk::Grid,
    /// The text the table is in.
    outside: Weak<Editor>,
    cells: RefCell<Vec<Vec<Rc<Editor>>>>,
    header: Cell<bool>,
    width: Cell<i32>,
}

fn install_css() {
    thread_local! {
        static PROVIDER: OnceCell<gtk::CssProvider> = const { OnceCell::new() };
    }
    PROVIDER.with(|p| {
        p.get_or_init(|| {
            let provider = gtk::CssProvider::new();
            provider.load_from_string(
                "grid.rich-table { border-top: 1px solid alpha(currentColor, .3); \
                   border-left: 1px solid alpha(currentColor, .3); margin: 6px 0; }\n\
                 textview.rich-in-cell { caret-color: transparent; }\n\
                 grid.rich-table textview { background: none; caret-color: currentColor; \
                   border-right: 1px solid alpha(currentColor, .3); \
                   border-bottom: 1px solid alpha(currentColor, .3); }\n\
                 grid.rich-table textview.rich-header { font-weight: bold; \
                   background: alpha(currentColor, .08); }\n\
                 button.rich-pick { min-width: 0; min-height: 0; padding: 0; }",
            );
            if let Some(display) = gdk::Display::default() {
                gtk::style_context_add_provider_for_display(
                    &display,
                    &provider,
                    gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
                );
            }
            provider
        });
    });
}

impl TableView {
    /// Builds the table. The images it uses are taken out of `images`.
    pub fn new(
        outside: &Rc<Editor>,
        table: &Table,
        width: i32,
        images: &mut Vec<AttachmentData>,
    ) -> Rc<Self> {
        install_css();
        let view = Rc::new(Self {
            grid: gtk::Grid::builder().css_classes(["rich-table"]).build(),
            outside: Rc::downgrade(outside),
            cells: RefCell::default(),
            header: Cell::new(false),
            width: Cell::new(width),
        });
        view.fill(table, images);
        view
    }

    fn fill(self: &Rc<Self>, table: &Table, images: &mut Vec<AttachmentData>) {
        let Some(outside) = self.outside.upgrade() else { return };
        while let Some(child) = self.grid.first_child() {
            self.grid.remove(&child);
        }
        self.header.set(table.header);
        let mut rows = Vec::new();
        for (row, cells) in table.rows.iter().enumerate() {
            let mut editors = Vec::new();
            for (column, content) in cells.iter().enumerate() {
                let view = gtk::TextView::builder()
                    .wrap_mode(gtk::WrapMode::WordChar)
                    .top_margin(4)
                    .bottom_margin(4)
                    .left_margin(6)
                    .right_margin(6)
                    .hexpand(true)
                    .accepts_tab(false)
                    .build();
                if row == 0 && table.header {
                    view.add_css_class("rich-header");
                }
                let place = Place { table: Rc::downgrade(self), row, column };
                let cell = Editor::for_cell(&outside, &view, place);
                let rich = RichText { paragraphs: content.clone() };
                cell.append(&rich, images);
                view.buffer().place_cursor(&view.buffer().start_iter());
                self.connect_cell(&cell);
                self.grid.attach(&view, column as i32, row as i32, 1, 1);
                editors.push(cell);
            }
            rows.push(editors);
        }
        self.cells.replace(rows);
        self.set_width(self.width.get());
    }

    fn connect_cell(self: &Rc<Self>, cell: &Rc<Editor>) {
        let outside = self.outside.clone();
        cell.buffer.connect_changed(move |_| {
            if let Some(e) = outside.upgrade() {
                e.touched();
            }
        });
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let (table, cell_ref) = (Rc::downgrade(self), Rc::downgrade(cell));
        keys.connect_key_pressed(move |_, key, _, mods| {
            let (Some(table), Some(cell)) = (table.upgrade(), cell_ref.upgrade()) else {
                return glib::Propagation::Proceed;
            };
            let used = gdk::ModifierType::CONTROL_MASK
                | gdk::ModifierType::ALT_MASK
                | gdk::ModifierType::SHIFT_MASK;
            let mods = mods & used;
            let plain = mods.is_empty();
            let (line, last) = {
                let b = &cell.buffer;
                (b.iter_at_mark(&b.get_insert()).line(), b.line_count() - 1)
            };
            let done = match key {
                gdk::Key::ISO_Left_Tab => table.step(&cell, false),
                gdk::Key::Tab if mods == gdk::ModifierType::SHIFT_MASK => table.step(&cell, false),
                gdk::Key::Tab if plain => table.step(&cell, true),
                gdk::Key::Up if plain && line == 0 => table.leave(&cell, false),
                gdk::Key::Down if plain && line == last => table.leave(&cell, true),
                _ => false,
            };
            if done { glib::Propagation::Stop } else { glib::Propagation::Proceed }
        });
        cell.view.add_controller(keys);
    }

    pub fn cell(&self, row: usize, column: usize) -> Option<Rc<Editor>> {
        self.cells.borrow().get(row)?.get(column).cloned()
    }

    fn size(&self) -> (usize, usize) {
        let cells = self.cells.borrow();
        (cells.len(), cells.first().map_or(0, Vec::len))
    }

    /// Tab and Shift+Tab: from cell to cell. Past the last one there is a new row.
    fn step(self: &Rc<Self>, from: &Editor, forward: bool) -> bool {
        let Some(place) = &from.cell else { return false };
        let (rows, columns) = self.size();
        let at = place.row * columns + place.column;
        if !forward {
            if at == 0 {
                return self.go_outside(false);
            }
            return self.focus((at - 1) / columns, (at - 1) % columns);
        }
        if at + 1 == rows * columns {
            self.run(Operation::RowBelow, place.row, 0);
            return true;
        }
        self.focus((at + 1) / columns, (at + 1) % columns)
    }

    /// Up in the first line of a cell, or down in the last one.
    fn leave(&self, from: &Editor, down: bool) -> bool {
        // A long line is shown as several.
        let mut at = from.buffer.iter_at_mark(&from.buffer.get_insert());
        let more = if down {
            from.view.forward_display_line(&mut at)
        } else {
            from.view.backward_display_line(&mut at)
        };
        let Some(place) = from.cell.as_ref().filter(|_| !more) else { return false };
        let row = if down { Some(place.row + 1) } else { place.row.checked_sub(1) };
        match row.filter(|r| *r < self.size().0) {
            Some(row) => self.focus(row, place.column),
            None => self.go_outside(down),
        }
    }

    fn focus(&self, row: usize, column: usize) -> bool {
        self.cell(row, column).is_some_and(|c| c.view.grab_focus())
    }

    fn go_outside(&self, after: bool) -> bool {
        self.outside.upgrade().is_some_and(|e| e.cursor_beside(self, after))
    }

    /// The table as it is written, and its images.
    pub fn read(&self) -> (Table, Vec<AttachmentData>) {
        let mut images: Vec<AttachmentData> = Vec::new();
        let mut read = |e: &Rc<Editor>| {
            let (rich, more) = e.document();
            images.extend(more);
            rich.paragraphs
        };
        let rows = self.cells.borrow().iter().map(|r| r.iter().map(&mut read).collect()).collect();
        (Table { rows, header: self.header.get() }, images)
    }

    /// Changes the table from the cell at `row` and `column`.
    pub fn run(self: &Rc<Self>, operation: Operation, row: usize, column: usize) {
        let (mut table, mut images) = self.read();
        let columns = table.columns();
        let empty = || vec![Paragraph::default()];
        let mut target = (row, column);
        match operation {
            Operation::RowAbove => table.rows.insert(row, vec![empty(); columns]),
            Operation::RowBelow => {
                table.rows.insert(row + 1, vec![empty(); columns]);
                target.0 += 1;
            }
            Operation::ColumnBefore => {
                table.rows.iter_mut().for_each(|r| r.insert(column, empty()))
            }
            Operation::ColumnAfter => {
                table.rows.iter_mut().for_each(|r| r.insert(column + 1, empty()));
                target.1 += 1;
            }
            Operation::Header => table.header = !table.header,
            Operation::DeleteRow if table.rows.len() > 1 => {
                table.rows.remove(row);
                table.header &= row > 0;
            }
            Operation::DeleteColumn if columns > 1 => table.rows.iter_mut().for_each(|r| {
                r.remove(column);
            }),
            Operation::DeleteRow | Operation::DeleteColumn | Operation::Delete => {
                if let Some(e) = self.outside.upgrade() {
                    e.remove_table(self);
                }
                return;
            }
        }
        self.fill(&table, &mut images);
        let (rows, columns) = self.size();
        if let Some(cell) = self.cell(target.0.min(rows - 1), target.1.min(columns - 1)) {
            cell.activate();
            cell.view.grab_focus();
        }
        if let Some(e) = self.outside.upgrade() {
            e.touched();
        }
    }

    /// Shares out the width between the columns.
    pub fn set_width(&self, width: i32) {
        self.width.set(width);
        let (_, columns) = self.size();
        let each = (width / columns.max(1) as i32).max(MIN_COLUMN);
        for cell in self.cells.borrow().iter().flatten() {
            cell.view.set_width_request(each);
        }
    }
}

impl Editor {
    pub(super) fn in_header_table(&self) -> bool {
        let table = self.cell.as_ref().and_then(|p| p.table.upgrade());
        table.is_some_and(|t| t.header.get())
    }

    /// Changes the table this cell is in.
    pub(super) fn table_operation(&self, operation: Operation) {
        let Some(place) = &self.cell else { return };
        if let Some(table) = place.table.upgrade() {
            table.run(operation, place.row, place.column);
        }
    }
}
