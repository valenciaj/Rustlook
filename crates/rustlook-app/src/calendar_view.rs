// SPDX-License-Identifier: GPL-3.0-or-later
//! Calendar view: month on the left (days with events or tasks marked) and, on the right, the
//! agenda of the chosen day and the following ones, its week or only that day, with the tasks
//! due. The hour grid of the week and the day is in `calendar_grid.rs`.

use crate::calendar_grid::{self, TimeGrid};
use crate::calendar_layout::{self, Block};
use crate::pim_files::{self, Kind};
use crate::shortcuts::{self, Command};
use adw::prelude::*;
use chrono::{Datelike, Duration, Local, NaiveDate, NaiveTime, TimeZone, Utc, Weekday};
use rustlook_core::config::CalendarMode;
use rustlook_core::{Event, Occurrence, Task, TaskStatus};
use rustlook_i18n::{msg, tr, trf};
use rustlook_service::Service;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::rc::{Rc, Weak};
use std::sync::Arc;

struct CalendarView {
    service: Arc<Service>,
    month: gtk::Calendar,
    agenda: gtk::ListBox,
    title: adw::WindowTitle,
    mode: Cell<CalendarMode>,
    toggles: Vec<(CalendarMode, gtk::ToggleButton)>,
    /// The agenda or the hour grid.
    pages: gtk::Stack,
    /// Names of the days, above the grid.
    heads: gtk::Box,
    all_day: gtk::Grid,
    all_day_scroll: gtk::ScrolledWindow,
    grid: TimeGrid,
    grid_scroll: gtk::ScrolledWindow,
    /// The grid has to move to the first hour as soon as it has a size.
    scroll_pending: Cell<bool>,
}

thread_local! {
    static OPEN: RefCell<Weak<CalendarView>> = const { RefCell::new(Weak::new()) };
}

/// Shows the calendar again with the new settings, if it is on screen.
pub fn refresh_open() {
    if let Some(v) = OPEN.with(|o| o.borrow().upgrade())
        && v.pages.is_mapped()
    {
        v.refresh();
    }
}

fn local_midnight(d: NaiveDate) -> chrono::DateTime<Utc> {
    let naive = d.and_time(NaiveTime::MIN);
    Local
        .from_local_datetime(&naive)
        .earliest()
        .map(|t| t.to_utc())
        .unwrap_or_else(|| naive.and_utc())
}

/// Day shown by an occurrence (all-day ones are in UTC, without time).
fn local_day(o: &Occurrence) -> NaiveDate {
    if o.event.event.all_day {
        o.start.date_naive()
    } else {
        o.start.with_timezone(&Local).date_naive()
    }
}

/// Day a task is due (all-day ones, without time, in UTC).
fn task_day(t: &Task) -> Option<NaiveDate> {
    let due = t.task.due?;
    Some(if t.task.all_day { due.date_naive() } else { due.with_timezone(&Local).date_naive() })
}

fn task_when(t: &Task) -> String {
    match t.task.due {
        Some(due) if !t.task.all_day => {
            trf!("Task · due at {}", due.with_timezone(&Local).format("%H:%M"))
        }
        _ => tr("Task").to_string(),
    }
}

/// What appears in the agenda: an occurrence of an event or a task due.
enum Entry {
    Event(Occurrence),
    Task(Task),
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

fn weekday(w: Weekday) -> &'static str {
    const DAYS: [&str; 7] = [
        msg!("Monday"),
        msg!("Tuesday"),
        msg!("Wednesday"),
        msg!("Thursday"),
        msg!("Friday"),
        msg!("Saturday"),
        msg!("Sunday"),
    ];
    tr(DAYS[w.num_days_from_monday() as usize])
}

/// Name of a day of the week, to start a text with.
pub fn weekday_name(w: Weekday) -> String {
    capitalize(weekday(w))
}

fn month_name(d: NaiveDate) -> &'static str {
    const MONTHS: [&str; 12] = [
        msg!("January"),
        msg!("February"),
        msg!("March"),
        msg!("April"),
        msg!("May"),
        msg!("June"),
        msg!("July"),
        msg!("August"),
        msg!("September"),
        msg!("October"),
        msg!("November"),
        msg!("December"),
    ];
    tr(MONTHS[d.month0() as usize])
}

pub(crate) fn day_label(d: NaiveDate) -> String {
    let today = Local::now().date_naive();
    let base = trf!("{} {} {}", weekday(d.weekday()), d.day(), month_name(d));
    capitalize(&match (d - today).num_days() {
        0 => trf!("today, {base}", base = base),
        1 => trf!("tomorrow, {base}", base = base),
        _ => base,
    })
}

/// "21 – 27 December 2026", from the first to the last day.
fn range_label(a: NaiveDate, b: NaiveDate) -> String {
    let (ma, mb) = (month_name(a), month_name(b));
    if a.month() == b.month() {
        trf!("{} – {} {month} {year}", a.day(), b.day(), month = ma, year = b.year())
    } else {
        trf!("{} {ma} – {} {mb} {year}", a.day(), b.day(), ma = ma, mb = mb, year = b.year())
    }
}

/// "09:30 – 10:00", in local time.
fn hours(o: &Occurrence) -> String {
    let time = |t: chrono::DateTime<Utc>| t.with_timezone(&Local).format("%H:%M").to_string();
    format!("{} – {}", time(o.start), time(o.end))
}

/// Button of an event or task in the day and week views.
fn chip(title: &str, detail: Option<&str>, title_lines: i32, tooltip: &str) -> gtk::Button {
    let line = |text: &str| {
        gtk::Label::builder()
            .label(text)
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .width_chars(1)
            .build()
    };
    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.set_valign(gtk::Align::Start);
    let title = line(title);
    if title_lines > 1 {
        title.set_wrap(true);
        title.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        title.set_lines(title_lines);
    }
    content.append(&title);
    if let Some(detail) = detail {
        let label = line(detail);
        label.add_css_class("dim-label");
        content.append(&label);
    }
    gtk::Button::builder()
        .child(&content)
        .tooltip_text(tooltip)
        .css_classes(["calendar-event", "caption"])
        .build()
}

impl CalendarView {
    fn selected(&self) -> NaiveDate {
        let d = self.month.date();
        NaiveDate::from_ymd_opt(d.year(), d.month() as u32, d.day_of_month() as u32)
            .unwrap_or_else(|| Local::now().date_naive())
    }

    /// Open tasks due on the days `[from, to)` (if they are shown in the agenda).
    fn tasks_in(&self, from: NaiveDate, to: NaiveDate) -> Vec<Task> {
        if !self.service.settings().tasks.show_in_calendar {
            return Vec::new();
        }
        // One day of margin: all-day ones are in UTC.
        let (a, b) =
            (local_midnight(from) - Duration::days(1), local_midnight(to) + Duration::days(1));
        let tasks = self.service.store().tasks_due_between(a, b).unwrap_or_default();
        tasks.into_iter().filter(|t| task_day(t).is_some_and(|d| d >= from && d < to)).collect()
    }

    fn refresh(self: &Rc<Self>) {
        self.refresh_marks();
        self.refresh_content();
    }

    /// The part on the right, according to the chosen view.
    fn refresh_content(self: &Rc<Self>) {
        match self.mode.get() {
            CalendarMode::Agenda => {
                self.pages.set_visible_child_name("agenda");
                self.refresh_agenda();
            }
            _ => {
                self.pages.set_visible_child_name("grid");
                self.refresh_grid();
            }
        }
    }

    /// Days in the hour grid: the first one and how many.
    fn grid_days(&self) -> (NaiveDate, usize) {
        let day = self.selected();
        if self.mode.get() == CalendarMode::Day {
            return (day, 1);
        }
        let first = self.service.settings().calendar.week_start.weekday();
        (calendar_layout::week_start(day, first), 7)
    }

    fn select(&self, day: NaiveDate) {
        let date = gtk::glib::DateTime::from_local(
            day.year(),
            day.month() as i32,
            day.day() as i32,
            0,
            0,
            0.0,
        );
        if let Ok(date) = date {
            self.month.select_day(&date);
        }
    }

    /// Previous (-1) or next (1) day, week or stretch of the agenda.
    fn step(&self, direction: i64) {
        let days = match self.mode.get() {
            CalendarMode::Agenda => self.service.settings().calendar.agenda_days.into(),
            CalendarMode::Week => 7,
            CalendarMode::Day => 1,
        };
        self.select(self.selected() + Duration::days(days * direction));
    }

    /// Presses the button of a view.
    fn show_mode(&self, mode: CalendarMode) {
        if let Some((_, toggle)) = self.toggles.iter().find(|(m, _)| *m == mode) {
            toggle.set_active(true);
        }
    }

    /// Changes the view and remembers it for the next time.
    fn set_mode(self: &Rc<Self>, mode: CalendarMode) {
        if self.mode.replace(mode) == mode {
            return;
        }
        self.scroll_pending.set(true);
        self.refresh_content();
        self.scroll_to_first_hour();
        let mut c = self.service.settings();
        c.calendar.view = mode;
        self.service.set_settings(&c);
        // Only this value is changed in the file: it may have been edited by hand.
        let saved = rustlook_service::config::default_config_path().and_then(|path| {
            let mut c = rustlook_service::config::load(&path)?;
            c.calendar.view = mode;
            rustlook_service::config::save(&path, &c)
        });
        if let Err(e) = saved {
            tracing::warn!("could not remember the calendar view: {e}");
        }
    }

    fn scroll_to_first_hour(&self) {
        let v = self.grid_scroll.vadjustment();
        if self.scroll_pending.get() && self.grid.is_mapped() && v.upper() > v.page_size() {
            self.scroll_pending.set(false);
            let hour = self.service.settings().calendar.day_start_hour as i32;
            // A little above, so that the hour can be read.
            v.set_value(f64::from(hour * self.grid.hour_height() - 10));
        }
    }

    fn open_event(self: &Rc<Self>, from: &impl IsA<gtk::Widget>, event: Event, day: NaiveDate) {
        let this = self.clone();
        crate::event_dialog::present(from, &self.service, Some(event), day, move || this.refresh());
    }

    fn open_task(self: &Rc<Self>, from: &impl IsA<gtk::Widget>, task: Task) {
        let this = self.clone();
        crate::task_dialog::present(
            from,
            &self.service,
            Some(task),
            Default::default(),
            move || this.refresh(),
        );
    }

    /// `minutes`: room it has in the grid (0 above it).
    fn event_chip(self: &Rc<Self>, o: &Occurrence, minutes: u32, day: NaiveDate) -> gtk::Button {
        let e = &o.event.event;
        let when = if e.all_day { tr("All day").to_string() } else { hours(o) };
        let mut detail = (minutes >= 60).then(|| when.clone());
        let mut tooltip = format!("{}\n{when}", e.summary);
        if !e.location.is_empty() {
            tooltip.push_str(&format!("\n{}", e.location));
            detail = detail.map(|d| format!("{d} · {}", e.location));
        }
        let button =
            chip(&e.summary, detail.as_deref(), if minutes >= 90 { 2 } else { 1 }, &tooltip);
        let (this, event) = (self.clone(), o.event.clone());
        button.connect_clicked(move |b| this.open_event(b, event.clone(), day));
        button
    }

    fn task_chip(self: &Rc<Self>, t: &Task) -> gtk::Button {
        let button = chip(
            &format!("☐ {}", t.task.summary),
            None,
            1,
            &format!("{}\n{}", t.task.summary, task_when(t)),
        );
        if t.task.overdue(Utc::now()) {
            button.add_css_class("error");
        }
        let (this, task) = (self.clone(), t.clone());
        button.connect_clicked(move |b| this.open_task(b, task.clone()));
        button
    }

    /// Day and week views: events by hour and, above, those that take up whole days.
    fn refresh_grid(self: &Rc<Self>) {
        let (first, days) = self.grid_days();
        let end = first + Duration::days(days as i64);
        self.title.set_subtitle(&if days == 1 {
            day_label(first)
        } else {
            range_label(first, end - Duration::days(1))
        });
        let colors: HashMap<i64, String> = self
            .service
            .store()
            .calendars()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|c| Some((c.id, calendar_grid::color_class(c.calendar.color.as_deref())?)))
            .collect();
        calendar_grid::install_css(colors.values().cloned().collect::<BTreeSet<_>>());
        let paint = |button: &gtk::Button, calendar: i64| {
            if let Some(class) = colors.get(&calendar) {
                button.add_css_class(class);
            }
        };

        // (first day, last day, button) of what goes above, and (block, button) by hour.
        let mut above: Vec<(usize, usize, gtk::Button)> = Vec::new();
        let mut timed: Vec<(gtk::Widget, Block)> = Vec::new();
        let occ = self
            .service
            .agenda(local_midnight(first), local_midnight(end), None)
            .unwrap_or_default();
        for o in &occ {
            let all_day = o.event.event.all_day;
            let local = |t: chrono::DateTime<Utc>| {
                if all_day { t.naive_utc() } else { t.with_timezone(&Local).naive_local() }
            };
            let (start, finish) = (local(o.start), local(o.end));
            if all_day || o.end - o.start >= Duration::days(1) {
                let last = (finish - Duration::seconds(1)).date().max(start.date());
                if last < first || start.date() >= end {
                    continue;
                }
                let button = self.event_chip(o, 0, start.date().max(first));
                paint(&button, o.event.event.calendar_id);
                let a = (start.date().max(first) - first).num_days() as usize;
                let b = (last - first).num_days().min(days as i64 - 1) as usize;
                above.push((a, b, button));
                continue;
            }
            for block in calendar_layout::split_days(start, finish, first, days) {
                let day = first + Duration::days(block.day as i64);
                let button = self.event_chip(o, block.end - block.start, day);
                paint(&button, o.event.event.calendar_id);
                timed.push((button.upcast(), block));
            }
        }
        for t in self.tasks_in(first, end) {
            let (Some(due), Some(day)) = (t.task.due, task_day(&t)) else { continue };
            let button = self.task_chip(&t);
            paint(&button, t.task.calendar_id);
            if t.task.all_day {
                let day = (day - first).num_days() as usize;
                above.push((day, day, button));
            } else {
                let at = due.with_timezone(&Local).naive_local();
                let block = calendar_layout::split_days(at, at, first, days).pop();
                timed.extend(block.map(|b| (button.upcast(), b)));
            }
        }
        calendar_layout::arrange(&mut timed);
        self.grid.set_content(first, days, timed);
        self.fill_heads(first, days);
        self.fill_all_day(days, above);
    }

    /// Names of the days; a click opens that day.
    fn fill_heads(self: &Rc<Self>, first: NaiveDate, days: usize) {
        while let Some(child) = self.heads.first_child() {
            self.heads.remove(&child);
        }
        // In the day view, the title already says it.
        self.heads.set_visible(days > 1);
        self.heads.set_margin_start(self.grid.gutter());
        let today = Local::now().date_naive();
        for i in 0..days {
            let day = first + Duration::days(i as i64);
            let short =
                [tr("Mon"), tr("Tue"), tr("Wed"), tr("Thu"), tr("Fri"), tr("Sat"), tr("Sun")]
                    [day.weekday().num_days_from_monday() as usize];
            let label = gtk::Label::builder()
                .label(format!("{} {}", capitalize(short), day.day()))
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .build();
            let button = gtk::Button::builder()
                .child(&label)
                .tooltip_text(day_label(day))
                .css_classes(["flat"])
                .build();
            if day == today {
                button.add_css_class("accent");
            }
            let this = self.clone();
            button.connect_clicked(move |_| {
                this.select(day);
                this.show_mode(CalendarMode::Day);
            });
            self.heads.append(&button);
        }
    }

    fn fill_all_day(&self, days: usize, above: Vec<(usize, usize, gtk::Button)>) {
        while let Some(child) = self.all_day.first_child() {
            self.all_day.remove(&child);
        }
        self.all_day.set_margin_start(self.grid.gutter());
        self.all_day_scroll.set_visible(!above.is_empty());
        // One empty cell per day, so that all the columns exist.
        for day in 0..days {
            let cell = gtk::Box::builder().hexpand(true).build();
            self.all_day.attach(&cell, day as i32, 0, 1, 1);
        }
        let spans: Vec<_> = above.iter().map(|(a, b, _)| (*a, *b)).collect();
        for ((a, b, button), row) in above.into_iter().zip(calendar_layout::rows(&spans)) {
            button.set_margin_start(2);
            button.set_margin_end(2);
            button.set_margin_bottom(2);
            self.all_day.attach(&button, a as i32, row as i32 + 1, (b - a + 1) as i32, 1);
        }
    }

    /// Marks the days with something on them in the visible month.
    fn refresh_marks(&self) {
        self.month.clear_marks();
        let (y, m) = (self.month.year(), self.month.month() as u32 + 1);
        let Some(first) = NaiveDate::from_ymd_opt(y, m, 1) else { return };
        let next = first.checked_add_months(chrono::Months::new(1)).unwrap_or(first);
        let Ok(occ) = self.service.agenda(local_midnight(first), local_midnight(next), None) else {
            return;
        };
        for t in self.tasks_in(first, next) {
            if let Some(d) = task_day(&t) {
                self.month.mark_day(d.day());
            }
        }
        for o in &occ {
            // An event spanning several days marks all of its days within the month.
            let mut d = local_day(o).max(first);
            let last = if o.event.event.all_day {
                (o.end - Duration::seconds(1)).date_naive()
            } else {
                (o.end - Duration::seconds(1)).with_timezone(&Local).date_naive()
            };
            while d <= last && d < next {
                self.month.mark_day(d.day());
                d += Duration::days(1);
            }
        }
    }

    fn refresh_agenda(self: &Rc<Self>) {
        let day = self.selected();
        self.title.set_subtitle(&day_label(day));
        while let Some(row) = self.agenda.row_at_index(0) {
            self.agenda.remove(&row);
        }
        let to = day + Duration::days(self.service.settings().calendar.agenda_days.into());
        let occ =
            self.service.agenda(local_midnight(day), local_midnight(to), None).unwrap_or_default();
        // By day; within each day, items without a time first.
        let mut entries: Vec<(NaiveDate, i64, Entry)> = occ
            .into_iter()
            // All-day events are in UTC: near midnight, the query also returns the neighbouring days.
            .filter(|o| {
                !o.event.event.all_day
                    || (o.end.max(o.start + Duration::seconds(1))
                        > day.and_time(NaiveTime::MIN).and_utc()
                        && o.start.date_naive() < to)
            })
            .map(|o| {
                let key = if o.event.event.all_day { i64::MIN } else { o.start.timestamp() };
                (local_day(&o).max(day), key, Entry::Event(o))
            })
            .collect();
        for t in self.tasks_in(day, to) {
            let Some(d) = task_day(&t) else { continue };
            let key = match t.task.due {
                Some(due) if !t.task.all_day => due.timestamp(),
                _ => i64::MIN + 1,
            };
            entries.push((d, key, Entry::Task(t)));
        }
        entries.sort_by_key(|(d, k, _)| (*d, *k));
        if entries.is_empty() {
            let row = adw::ActionRow::builder()
                .title(tr("Nothing on these days"))
                .subtitle(tr("Press + to create an event."))
                .build();
            row.set_activatable(false);
            self.agenda.append(&row);
            return;
        }
        let mut current: Option<NaiveDate> = None;
        for (d, _, entry) in entries {
            if current != Some(d) {
                current = Some(d);
                let header = gtk::Label::builder()
                    .label(day_label(d))
                    .xalign(0.0)
                    .css_classes(["heading"])
                    .margin_top(12)
                    .margin_start(12)
                    .margin_bottom(4)
                    .build();
                let hrow = gtk::ListBoxRow::builder()
                    .child(&header)
                    .activatable(false)
                    .selectable(false)
                    .build();
                self.agenda.append(&hrow);
            }
            let o = match entry {
                Entry::Event(o) => o,
                Entry::Task(t) => {
                    self.agenda.append(&self.task_row(t));
                    continue;
                }
            };
            let e = &o.event.event;
            let when = if e.all_day { tr("All day").to_string() } else { hours(&o) };
            let mut subtitle = when;
            if !e.location.is_empty() {
                subtitle.push_str(&format!(" · {}", e.location));
            }
            let row = adw::ActionRow::builder()
                .title(gtk::glib::markup_escape_text(&e.summary).as_str())
                .subtitle(gtk::glib::markup_escape_text(&subtitle).as_str())
                .activatable(true)
                .build();
            if e.rrule.is_some() {
                row.add_suffix(&gtk::Image::from_icon_name("media-playlist-repeat-symbolic"));
            }
            let (this, ev) = (self.clone(), o.event.clone());
            row.connect_activated(move |r| this.open_event(r, ev.clone(), d));
            self.agenda.append(&row);
        }
    }
}

impl CalendarView {
    /// Row of a task in the agenda: done checkbox and, on click, the details.
    fn task_row(self: &Rc<Self>, t: Task) -> adw::ActionRow {
        let subtitle = task_when(&t);
        let row = adw::ActionRow::builder()
            .title(gtk::glib::markup_escape_text(&t.task.summary).as_str())
            .subtitle(subtitle)
            .activatable(true)
            .build();
        if t.task.overdue(Utc::now()) {
            row.add_css_class("error");
        }
        let check =
            gtk::CheckButton::builder().valign(gtk::Align::Center).tooltip_text(tr("Done")).build();
        row.add_prefix(&check);
        {
            let (this, id) = (self.clone(), t.id);
            check.connect_toggled(move |_| {
                if let Err(e) = this.service.store().set_task_status(id, TaskStatus::Completed) {
                    tracing::warn!(task = id, "could not mark the task: {e}");
                }
                this.refresh();
            });
        }
        let this = self.clone();
        row.connect_activated(move |r| this.open_task(r, t.clone()));
        row
    }
}

pub fn build(service: &Arc<Service>) -> gtk::Widget {
    let month = gtk::Calendar::builder()
        .margin_start(12)
        .margin_end(12)
        .margin_top(6)
        .valign(gtk::Align::Start)
        .build();
    let agenda = gtk::ListBox::builder()
        .css_classes(["boxed-list"])
        .selection_mode(gtk::SelectionMode::None)
        .margin_start(12)
        .margin_end(12)
        .margin_top(12)
        .margin_bottom(12)
        .valign(gtk::Align::Start)
        .build();
    let title = adw::WindowTitle::new(tr("Calendar"), "");
    let mode = service.settings().calendar.view;
    let switcher = gtk::Box::builder().css_classes(["linked"]).build();
    let mut toggles: Vec<(CalendarMode, gtk::ToggleButton)> = Vec::new();
    for m in CalendarMode::ALL {
        let toggle = gtk::ToggleButton::builder().label(m.label()).active(m == mode).build();
        toggle.set_group(toggles.first().map(|(_, t)| t));
        switcher.append(&toggle);
        toggles.push((m, toggle));
    }
    let agenda_scroll = gtk::ScrolledWindow::builder()
        .child(&adw::Clamp::builder().maximum_size(720).child(&agenda).build())
        .vexpand(true)
        .build();
    let heads = gtk::Box::builder().homogeneous(true).build();
    let all_day = gtk::Grid::builder().column_homogeneous(true).build();
    let all_day_scroll = gtk::ScrolledWindow::builder()
        .child(&all_day)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(130)
        .build();
    let view = Rc::new_cyclic(|weak: &Weak<CalendarView>| {
        let weak = weak.clone();
        let grid = TimeGrid::new(move |grid, day, time| {
            let Some(v) = weak.upgrade() else { return };
            let v2 = v.clone();
            let saved = move || v2.refresh();
            crate::event_dialog::present_at(grid, &v.service, None, day, Some(time), saved);
        });
        let grid_scroll = gtk::ScrolledWindow::builder()
            .child(&grid)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .build();
        CalendarView {
            service: service.clone(),
            month: month.clone(),
            agenda,
            title,
            mode: Cell::new(mode),
            toggles,
            pages: gtk::Stack::new(),
            heads,
            all_day,
            all_day_scroll,
            grid,
            grid_scroll,
            scroll_pending: Cell::new(true),
        }
    });
    OPEN.with(|o| o.replace(Rc::downgrade(&view)));
    let hour_view = gtk::Box::new(gtk::Orientation::Vertical, 0);
    hour_view.append(&view.heads);
    hour_view.append(&view.all_day_scroll);
    hour_view.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    hour_view.append(&view.grid_scroll);
    view.pages.add_named(&agenda_scroll, Some("agenda"));
    view.pages.add_named(&hour_view, Some("grid"));

    let today = gtk::Button::builder().label(tr("Today")).build();
    let add = gtk::Button::builder().icon_name("list-add-symbolic").build();
    shortcuts::tooltip(&add, tr("New event"), Command::New);
    let add_task = gtk::Button::builder()
        .icon_name("object-select-symbolic")
        .tooltip_text(tr("New task for this day"))
        .build();
    let side_header = adw::HeaderBar::new();
    side_header.pack_start(&today);
    let side = adw::ToolbarView::new();
    side.add_top_bar(&side_header);
    side.set_content(Some(&month));
    let side_page = adw::NavigationPage::builder().title(tr("Calendar")).child(&side).build();

    let toasts = adw::ToastOverlay::new();
    let content_header = adw::HeaderBar::builder().title_widget(&view.title).build();
    content_header.pack_end(&add);
    content_header.pack_end(&add_task);
    let steps = [
        ("go-previous-symbolic", tr("Previous days"), -1),
        ("go-next-symbolic", tr("Next days"), 1),
    ];
    for (icon, tooltip, direction) in steps {
        let button = gtk::Button::builder().icon_name(icon).tooltip_text(tooltip).build();
        let v = view.clone();
        button.connect_clicked(move |_| v.step(direction));
        content_header.pack_start(&button);
    }
    content_header.pack_start(&switcher);
    for (mode, toggle) in &view.toggles {
        let (v, mode) = (view.clone(), *mode);
        toggle.connect_toggled(move |t| {
            if t.is_active() {
                v.set_mode(mode);
            }
        });
    }
    {
        // The height is not known until the grid is on screen.
        let v = view.clone();
        view.grid_scroll.vadjustment().connect_changed(move |_| {
            if v.scroll_pending.get() {
                let v = v.clone();
                gtk::glib::idle_add_local_once(move || v.scroll_to_first_hour());
            }
        });
    }
    let sync = {
        let v = view.clone();
        crate::dav_sync::button(service, &toasts, move || v.refresh())
    };
    let files = {
        let v = view.clone();
        pim_files::button(Kind::Calendar, service, &toasts, move || v.refresh())
    };
    side_header.pack_end(&files);
    side_header.pack_end(&sync);
    let content = adw::ToolbarView::new();
    content.add_top_bar(&content_header);
    {
        let v = view.clone();
        content.add_top_bar(&crate::conflicts::banner(service, move || v.refresh()));
    }
    content.set_content(Some(&view.pages));
    let content_page = adw::NavigationPage::builder().title(tr("Agenda")).child(&content).build();
    let split = adw::NavigationSplitView::builder()
        .sidebar(&side_page)
        .content(&content_page)
        .min_sidebar_width(300.0)
        .build();

    {
        let v = view.clone();
        month.connect_day_selected(move |_| v.refresh_content());
    }
    for prop in ["month", "year"] {
        let v = view.clone();
        month.connect_notify_local(Some(prop), move |_, _| v.refresh_marks());
    }
    {
        let m = month.clone();
        today.connect_clicked(move |_| {
            if let Ok(now) = gtk::glib::DateTime::now_local() {
                m.select_day(&now);
            }
        });
    }
    {
        let v = view.clone();
        add.connect_clicked(move |b| {
            let v2 = v.clone();
            crate::event_dialog::present(b, &v.service, None, v.selected(), move || v2.refresh());
        });
    }
    {
        let v = view.clone();
        add_task.connect_clicked(move |b| {
            let v2 = v.clone();
            let start = crate::task_dialog::Start { due: Some(v.selected()), ..Default::default() };
            crate::task_dialog::present(b, &v.service, None, start, move || v2.refresh());
        });
    }
    view.refresh();
    // On returning to the view, in case there were changes (API, sync).
    {
        let v = view.clone();
        split.connect_map(move |_| v.refresh());
    }
    shortcuts::on(&split, move |command| match command {
        Command::New => shortcuts::press(&add),
        Command::Refresh => shortcuts::press(&sync),
        _ => false,
    });
    toasts.set_child(Some(&split));
    toasts.upcast()
}
