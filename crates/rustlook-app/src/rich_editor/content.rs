// SPDX-License-Identifier: GPL-3.0-or-later
//! What is written in the editor: reading it, loading it and inserting ready-made pieces, tables
//! and the signature.

use super::*;

/// Line that comes before the signature.
const SEPARATOR: &str = "-- ";

/// Text with formatting and the images it shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Piece {
    pub rich: RichText,
    pub images: Vec<AttachmentData>,
}

impl Piece {
    pub fn new(text: &str, html: Option<&str>, images: &[AttachmentData]) -> Self {
        let rich = html.map_or_else(|| RichText::from_plain(text), RichText::from_html);
        Self { rich, images: images.to_vec() }
    }

    /// Plain text, HTML if it has any formatting, and images: the way it is stored.
    pub fn parts(self) -> (String, Option<String>, Vec<AttachmentData>) {
        let html = self.rich.is_formatted().then(|| self.rich.to_html());
        (self.rich.to_plain(), html, self.images)
    }

    /// Removes the empty lines at the end.
    pub fn trim_end(mut self) -> Self {
        let empty = |p: &Paragraph| {
            let blank = |s: &Span| matches!(s, Span::Text { text, .. } if text.trim().is_empty());
            p.list.is_none() && p.block == Block::Text && p.spans.iter().all(blank)
        };
        while self.rich.paragraphs.last().is_some_and(empty) {
            self.rich.paragraphs.pop();
        }
        self
    }
}

/// Where a signature goes if there is none yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignaturePlace {
    Start,
    End,
    /// Above the message being answered, or at the end if there is not one.
    AboveQuote,
}

impl Editor {
    /// Puts a message in the editor. Returns the attachments that are not in the text.
    pub fn load(
        self: &Rc<Self>,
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
        self.last_line.take();
        self.append_rich(&rich, attachments)
    }

    /// Adds HTML below what is written, with the formatting that can be edited here. Returns the
    /// attachments that are not in the text.
    pub fn append_html(
        self: &Rc<Self>,
        html: &str,
        attachments: &[AttachmentData],
    ) -> Vec<AttachmentData> {
        let mut rich = RichText::from_html(html);
        rich.paragraphs.splice(0..0, [Paragraph::default(), Paragraph::default()]);
        self.append_rich(&rich, attachments)
    }

    /// Adds text from the end of the last line.
    fn append_rich(
        self: &Rc<Self>,
        rich: &RichText,
        attachments: &[AttachmentData],
    ) -> Vec<AttachmentData> {
        let mut rest = attachments.to_vec();
        self.append(rich, &mut rest);
        for a in &mut rest {
            a.content_id = None;
        }
        rest
    }

    /// The same, taking out of `images` the ones it uses.
    pub(super) fn append(self: &Rc<Self>, rich: &RichText, images: &mut Vec<AttachmentData>) {
        self.buffer.begin_irreversible_action();
        self.put(rich, images, self.buffer.char_count());
        self.buffer.end_irreversible_action();
    }

    /// Writes `rich` at `offset`; its first line continues the one that is there, which keeps
    /// its formatting if it was not empty. The images it uses are taken out of `images`.
    /// Returns where it ends.
    fn put(self: &Rc<Self>, rich: &RichText, images: &mut Vec<AttachmentData>, offset: i32) -> i32 {
        let flat = self.cell.is_some().then(|| rich.clone().for_cell());
        let rich = flat.as_ref().unwrap_or(rich);
        let at = self.buffer.iter_at_offset(offset);
        let first = at.line();
        let goes_on = !(at.starts_line() && at.ends_line());
        let old = self.line_style(first);
        // The history starts again: what was deleted can no longer be undone in its place.
        self.deleted.take();
        let mark = self.buffer.create_mark(None, &at, false);
        self.quietly(|| {
            for (i, p) in rich.paragraphs.iter().enumerate() {
                if i > 0 {
                    self.put_text(&mark, "\n", &Style::default());
                }
                match &p.block {
                    Block::Text => {}
                    Block::Rule => {
                        let rule = gtk::Separator::builder()
                            .width_request(self.width.get())
                            .margin_top(6)
                            .margin_bottom(6)
                            .build();
                        self.put_widget(&mark, Widget::Rule(rule));
                    }
                    Block::Table(t) => {
                        let table = TableView::new(self, t, self.width.get(), images);
                        self.put_widget(&mark, Widget::Table(table));
                    }
                }
                for s in &p.spans {
                    match s {
                        Span::Text { text, style } => self.put_text(&mark, text, style),
                        Span::Image { content_id, name, .. } => {
                            let found = images
                                .iter()
                                .position(|a| a.content_id.as_ref() == Some(content_id));
                            let image = found.map(|i| {
                                (i, InlineImage::new(images[i].clone(), self.cell.is_some()))
                            });
                            match image {
                                Some((i, Ok(image))) => {
                                    images.remove(i);
                                    let mut at = self.buffer.iter_at_mark(&mark);
                                    self.buffer.insert_paintable(&mut at, &image);
                                }
                                // It stays among the attachments, if it is there.
                                _ => self.put_text(&mark, &format!("[{name}]"), &Style::default()),
                            }
                        }
                    }
                }
            }
            for (i, p) in rich.paragraphs.iter().enumerate() {
                let line = first + i as i32;
                if i == 0 && goes_on {
                    self.apply_line(line, old);
                    continue;
                }
                self.apply_line(line, p.line);
                if let Some(kind) = p.list {
                    self.insert_marker(line, kind, 1);
                }
            }
            self.fix_markers();
        });
        let end = self.buffer.iter_at_mark(&mark).offset();
        self.buffer.delete_mark(&mark);
        end
    }

    fn put_text(&self, mark: &gtk::TextMark, text: &str, style: &Style) {
        let mut end = self.buffer.iter_at_mark(mark);
        let start = end.offset();
        self.buffer.insert(&mut end, text);
        let start = self.buffer.iter_at_offset(start);
        // What was around it does not count.
        for t in self.tags(|n| n.starts_with(LINK) || n == BULLET || n == NUMBER) {
            self.buffer.remove_tag(&t, &start, &end);
        }
        self.apply_style(style, &start, &end);
        if let Some(url) = &style.link {
            self.buffer.apply_tag(&self.tag_for(url), &start, &end);
        }
    }

    // --- Tables and horizontal lines --------------------------------------------------------

    fn put_widget(&self, mark: &gtk::TextMark, widget: Widget) {
        let mut at = self.buffer.iter_at_mark(mark);
        let anchor = self.buffer.create_child_anchor(&mut at);
        self.add_widget(anchor, widget);
    }

    fn add_widget(&self, anchor: gtk::TextChildAnchor, widget: Widget) {
        match &widget {
            Widget::Rule(w) => self.view.add_child_at_anchor(w, &anchor),
            Widget::Table(t) => self.view.add_child_at_anchor(&t.grid, &anchor),
        }
        self.widgets.borrow_mut().push((anchor, widget));
    }

    fn widget_at(&self, at: &gtk::TextIter) -> Option<Widget> {
        let anchor = at.child_anchor()?;
        self.widgets.borrow().iter().find(|(a, _)| *a == anchor).map(|(_, w)| w.clone())
    }

    /// Where a table is in the text.
    fn find_table(&self, table: &TableView) -> Option<gtk::TextIter> {
        let widgets = self.widgets.borrow();
        let (anchor, _) = widgets.iter().find(|(a, w)| {
            matches!(w, Widget::Table(t) if std::ptr::eq(&**t, table)) && !a.is_deleted()
        })?;
        Some(self.buffer.iter_at_child_anchor(anchor))
    }

    pub(super) fn insert_table(self: &Rc<Self>, rows: usize, columns: usize) {
        if self.cell.is_some() {
            return;
        }
        let table = Table { header: rows > 1, ..Table::new(rows, columns) };
        self.insert_block(Block::Table(table));
        let last = self.widgets.borrow().last().map(|(_, w)| w.clone());
        if let Some(cell) = match last {
            Some(Widget::Table(t)) => t.cell(0, 0),
            _ => None,
        } {
            cell.activate();
            // It cannot take the focus until it is placed.
            glib::idle_add_local_once(move || {
                cell.view.grab_focus();
            });
        }
    }

    pub(super) fn insert_rule(self: &Rc<Self>) {
        if self.cell.is_some() {
            return self.say(tr("A table cannot contain horizontal lines"));
        }
        self.insert_block(Block::Rule);
        self.focus();
    }

    fn insert_block(self: &Rc<Self>, block: Block) {
        let rich = RichText { paragraphs: vec![Paragraph::of_block(block)] };
        self.insert(&Piece { rich, images: Vec::new() });
    }

    pub(super) fn remove_table(self: &Rc<Self>, table: &TableView) {
        if let Some(mut start) = self.find_table(table) {
            let mut end = start;
            end.forward_char();
            self.activate();
            self.view.grab_focus();
            self.buffer.begin_user_action();
            self.buffer.delete(&mut start, &mut end);
            self.buffer.end_user_action();
            self.buffer.place_cursor(&start);
        }
    }

    /// Takes the cursor out of a table.
    pub(super) fn cursor_beside(self: &Rc<Self>, table: &TableView, after: bool) -> bool {
        let Some(mut at) = self.find_table(table) else { return false };
        if after {
            at.forward_char();
            if !at.is_end() {
                at.forward_char();
            }
        } else {
            at.backward_char();
        }
        self.buffer.place_cursor(&at);
        self.view.grab_focus()
    }

    /// The undo history only knows about text. When a table, a line or an image is deleted, the
    /// history starts again there, and what was deleted is kept to be what is undone first.
    pub(super) fn connect_deleted(self: &Rc<Self>) {
        let e = Rc::downgrade(self);
        self.buffer.connect_delete_range(move |_, start, end| {
            let Some(e) = e.upgrade().filter(|e| !e.busy.get()) else { return };
            let empties = start.starts_line().then(|| e.tagged_line(start));
            e.emptied.set(empties);
            let mut at = *start;
            while at < *end && at.char() != OBJECT {
                at.forward_char();
            }
            if at < *end {
                let piece = e.read(start.offset(), end.offset());
                e.deleted.replace(Some(Deleted { at: start.offset(), piece, new: true }));
            }
        });
        let e = Rc::downgrade(self);
        self.buffer.connect_end_user_action(move |b| {
            let Some(e) = e.upgrade() else { return };
            let new = e.deleted.borrow_mut().as_mut().is_some_and(|d| std::mem::take(&mut d.new));
            if new {
                // The action is not over yet for the history.
                let b = b.clone();
                glib::idle_add_local_full(glib::Priority::HIGH, move || {
                    b.begin_irreversible_action();
                    b.end_irreversible_action();
                    glib::ControlFlow::Break
                });
            }
        });
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let e = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, mods| {
            let undo = matches!(key, gdk::Key::z | gdk::Key::Z)
                && mods.intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::META_MASK)
                && !mods.contains(gdk::ModifierType::SHIFT_MASK);
            if undo && e.upgrade().is_some_and(|e| e.undelete()) {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        self.view.add_controller(keys);
    }

    /// Undoes the deletion that started the history, if everything after it is undone already.
    pub(super) fn undelete(self: &Rc<Self>) -> bool {
        if self.buffer.can_undo() {
            return false;
        }
        let Some(Deleted { at, piece, .. }) = self.deleted.take() else { return false };
        self.buffer.begin_irreversible_action();
        let end = self.put(&piece.rich, &mut piece.images.clone(), at);
        self.buffer.end_irreversible_action();
        self.buffer.place_cursor(&self.buffer.iter_at_offset(end));
        self.touched();
        true
    }

    // --- Ready-made pieces ------------------------------------------------------------------

    /// Inserts a piece where the cursor is, instead of the selection. One line without
    /// formatting of its own continues the current line; the rest goes in lines apart.
    pub fn insert(self: &Rc<Self>, piece: &Piece) {
        if self.format == ComposeFormat::Plain {
            self.buffer.delete_selection(true, true);
            self.buffer.insert_at_cursor(&piece.rich.to_plain());
            return;
        }
        let mut rich = piece.rich.clone();
        let inline = matches!(rich.paragraphs.as_slice(),
            [p] if p.block == Block::Text && p.list.is_none() && p.line == LineStyle::default());
        self.buffer.begin_irreversible_action();
        self.quietly(|| {
            self.buffer.delete_selection(true, true);
        });
        self.buffer.end_irreversible_action();
        let at = self.buffer.iter_at_mark(&self.buffer.get_insert());
        // The cursor does not stay next to a table, but below it.
        let mut next_line = 0;
        if !inline {
            if at > self.marker_end(&self.line_start(at.line()))
                || self.list_of(at.line()).is_some()
            {
                rich.paragraphs.insert(0, Paragraph::default());
            }
            // There is always a line to go on writing in.
            let block = rich.paragraphs.last().is_some_and(|p| p.block != Block::Text);
            let mut after = at;
            if !at.ends_line() || (block && !after.forward_line()) {
                rich.paragraphs.push(Paragraph::default());
            } else {
                next_line = i32::from(block);
            }
        }
        self.buffer.begin_irreversible_action();
        let end = self.put(&rich, &mut piece.images.clone(), at.offset());
        self.buffer.end_irreversible_action();
        self.buffer.place_cursor(&self.buffer.iter_at_offset(end + next_line));
        self.touched();
        self.show_state();
    }

    /// Inserts in the text in use, which can be a cell of a table.
    pub fn insert_active(&self, piece: &Piece) {
        if let Some(e) = self.tools.active() {
            e.insert(piece);
            e.view.grab_focus();
        }
    }

    /// The selected text, if there is any.
    pub fn selection(&self) -> Option<Piece> {
        let e = self.tools.active()?;
        let (start, end) = e.buffer.selection_bounds()?;
        Some(e.read(start.offset(), end.offset()))
    }

    // --- Signature --------------------------------------------------------------------------

    /// Limits of the signature, with its separator.
    fn signature_range(&self) -> Option<(i32, i32)> {
        let signature = self.signature.borrow();
        let (start, end) = signature.as_ref()?;
        let [start, end] = [start, end].map(|m| self.buffer.iter_at_mark(m).offset());
        // What is typed at either end is not part of it, so without text they can cross.
        Some((start, end.max(start)))
    }

    /// Puts a signature, instead of the previous one. `None` removes it.
    pub fn set_signature(self: &Rc<Self>, signature: Option<&Piece>, place: SignaturePlace) {
        self.deleted.take();
        self.buffer.begin_irreversible_action();
        let old = self.signature_range();
        if let Some((start, end)) = old {
            self.quietly(|| {
                let (mut a, mut b) =
                    (self.buffer.iter_at_offset(start), self.buffer.iter_at_offset(end));
                self.buffer.delete(&mut a, &mut b);
                self.apply_line(a.line(), LineStyle::default());
            });
        }
        if let Some(s) = signature {
            let blank = Paragraph::default;
            let (at, before, after) = match (old, place) {
                (Some((start, _)), _) => {
                    let at = self.buffer.iter_at_offset(start);
                    (start, usize::from(!at.starts_line()), usize::from(!at.ends_line()))
                }
                (None, SignaturePlace::Start) => (0, 2, 0),
                (None, SignaturePlace::End) => (self.buffer.char_count(), 2, 0),
                (None, SignaturePlace::AboveQuote) => match self.quote_start() {
                    Some(at) => (at, 0, 2),
                    None => (self.buffer.char_count(), 2, 0),
                },
            };
            let mut separator = blank();
            separator.push_text(SEPARATOR, &Style::default());
            let mut paragraphs = vec![blank(); before];
            paragraphs.push(separator);
            if self.format == ComposeFormat::Plain {
                paragraphs.extend(RichText::from_plain(&s.rich.to_plain()).paragraphs);
            } else {
                paragraphs.extend(s.rich.paragraphs.iter().cloned());
            }
            let lines = paragraphs.len() - before;
            paragraphs.extend(vec![blank(); after]);
            let first = self.buffer.iter_at_offset(at).line() + before as i32;
            let cursor = self.buffer.cursor_position();
            let images = &mut s.images.clone();
            self.put(&RichText { paragraphs }, images, at);
            if cursor <= at {
                // It was pushed by the new text.
                self.buffer.place_cursor(&self.buffer.iter_at_offset(cursor));
            }
            self.mark_signature(first, lines);
        }
        self.buffer.end_irreversible_action();
        self.touched();
    }

    fn mark_signature(&self, first: i32, lines: usize) {
        let start = self.line_start(first);
        let mut end = self.line_start(first + lines as i32 - 1);
        if !end.ends_line() {
            end.forward_to_line_end();
        }
        let marks = (
            self.buffer.create_mark(None, &start, false),
            self.buffer.create_mark(None, &end, true),
        );
        if let Some((a, b)) = self.signature.replace(Some(marks)) {
            self.buffer.delete_mark(&a);
            self.buffer.delete_mark(&b);
        }
    }

    /// Looks in a message already written for one of these signatures. Returns which one it is.
    pub fn find_signature(&self, signatures: &[Piece]) -> Option<usize> {
        let (all, _) = self.document();
        let text = |p: &[Paragraph]| {
            let text = RichText { paragraphs: p.to_vec() }.to_plain();
            text.lines().map(str::trim_end).collect::<Vec<_>>().join("\n")
        };
        for (line, p) in all.paragraphs.iter().enumerate() {
            if text(std::slice::from_ref(p)) != SEPARATOR.trim_end() {
                continue;
            }
            for (i, s) in signatures.iter().enumerate() {
                let own = RichText::from_plain(&s.rich.to_plain());
                // Without formatting, a table is several lines.
                let own = if self.format == ComposeFormat::Plain { &own } else { &s.rich };
                let lines = own.paragraphs.len();
                let written = all.paragraphs.get(line + 1..line + 1 + lines);
                if written.is_some_and(|w| text(w) == text(&own.paragraphs)) {
                    self.mark_signature(line as i32, lines + 1);
                    return Some(i);
                }
            }
        }
        None
    }

    /// Start of the introduction ("Ana wrote:") of the lines that start with `>`.
    fn quote_start(&self) -> Option<i32> {
        let starts_quote = |l: &i32| self.line_start(*l).char() == '>';
        let mut line = (0..self.buffer.line_count()).find(starts_quote)?;
        while line > 0 && !self.line_start(line - 1).ends_line() {
            line -= 1;
        }
        Some(self.line_start(line).offset())
    }

    // --- Reading ----------------------------------------------------------------------------

    /// What is written, as text with formatting, and its images.
    pub(super) fn document(&self) -> (RichText, Vec<AttachmentData>) {
        let all = self.read(0, self.buffer.char_count());
        (all.rich, all.images)
    }

    pub fn piece(&self) -> Piece {
        self.read(0, self.buffer.char_count())
    }

    /// What is written, without the signature.
    pub fn piece_without_signature(&self) -> Piece {
        let Some((start, end)) = self.signature_range() else { return self.piece() };
        let mut piece = self.read(0, start);
        let rest = self.read(end, self.buffer.char_count());
        // Both halves have the line where the signature was.
        piece.rich.paragraphs.extend(rest.rich.paragraphs.into_iter().skip(1));
        for i in rest.images {
            if !piece.images.contains(&i) {
                piece.images.push(i);
            }
        }
        piece
    }

    fn read(&self, from: i32, to: i32) -> Piece {
        let mut images: Vec<AttachmentData> = Vec::new();
        // The same image pasted twice is sent once.
        let mut add = |image: AttachmentData| {
            if !images.iter().any(|i| i.content_id == image.content_id) {
                images.push(image);
            }
        };
        let mut paragraphs = Vec::new();
        let (from, to) = (self.buffer.iter_at_offset(from), self.buffer.iter_at_offset(to));
        for line in from.line()..=to.line() {
            let start = self.line_start(line);
            let text = self.marker_end(&start);
            let mut at = text.max(from);
            let mut end = start;
            if !end.ends_line() {
                end.forward_to_line_end();
            }
            // Some words of a line do not have the formatting of the line.
            let whole = from.line() != to.line() || (from <= text && to >= end);
            let end = end.min(to);
            let formatting = || Paragraph {
                list: self.marker_at(&start).filter(|_| whole),
                line: if whole { self.line_style(line) } else { LineStyle::default() },
                ..Default::default()
            };
            let mut p = formatting();
            // Tables and lines are apart from the text around them.
            let mut split = false;
            while at < end {
                let mut next = at;
                if let Some(widget) = self.widget_at(&at) {
                    next.forward_char();
                    if !p.spans.is_empty() {
                        paragraphs.push(std::mem::replace(&mut p, formatting()));
                    }
                    let block = match widget {
                        Widget::Rule(_) => Block::Rule,
                        Widget::Table(t) => {
                            let (table, more) = t.read();
                            more.into_iter().for_each(&mut add);
                            Block::Table(table)
                        }
                    };
                    let mut block = Paragraph::of_block(block);
                    block.line.quote = p.line.quote;
                    paragraphs.push(block);
                    split = true;
                } else if let Some(image) = at.paintable().and_downcast::<InlineImage>() {
                    next.forward_char();
                    if let Some(data) = image.data() {
                        add(data.clone());
                        p.spans.push(Span::Image {
                            content_id: data.content_id.clone().unwrap_or_default(),
                            name: data.filename.clone().unwrap_or_else(|| tr("image").into()),
                            width: u32::try_from(image.intrinsic_width()).ok(),
                        });
                    }
                } else {
                    let style = self.style_at(&at);
                    next.forward_char();
                    while next < end
                        && next.char() != OBJECT
                        && !next.toggles_tag(None::<&gtk::TextTag>)
                    {
                        next.forward_char();
                    }
                    // Without the character left where there was an image or widget.
                    p.push_text(&self.buffer.text(&at, &next, true).replace(OBJECT, ""), &style);
                }
                at = next;
            }
            if !split || !p.spans.is_empty() {
                paragraphs.push(p);
            }
        }
        Piece { rich: RichText { paragraphs }, images }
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
