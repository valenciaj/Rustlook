// SPDX-License-Identifier: GPL-3.0-or-later
//! Search filters: the form shared by the "Filters" button of the search and the editor of
//! virtual folders, and the strip that says what is being filtered.

use crate::icons::RowIcon;
use adw::prelude::*;
use chrono::{Datelike, NaiveDate};
use gtk::glib;
use rustlook_core::{Account, Label, SearchCriteria};
use rustlook_i18n::{tr, trf};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

/// Bytes in a megabyte, as GLib shows sizes.
const MB: f64 = 1_000_000.0;

type Callback = Rc<dyn Fn()>;

pub struct FilterForm {
    sender: adw::EntryRow,
    recipient: adw::EntryRow,
    account: adw::ComboRow,
    label: adw::ComboRow,
    attachments: adw::SwitchRow,
    unread: adw::SwitchRow,
    flagged: adw::SwitchRow,
    days: adw::SpinRow,
    from: DateRow,
    to: DateRow,
    min_size: SizeRow,
    max_size: SizeRow,
    trash: adw::SwitchRow,
    /// What the account and label rows offer after "All" and "Any".
    accounts: RefCell<Vec<Account>>,
    labels: RefCell<Vec<Label>>,
    changed: RefCell<Option<Callback>>,
    /// The form is being filled in by the program, not by the user.
    filling: Cell<bool>,
    /// Pending notice: one for all the keys typed in a row.
    pending: RefCell<Option<glib::SourceId>>,
}

impl FilterForm {
    pub fn new(accounts: &[Account], labels: &[Label]) -> Rc<Self> {
        let entry =
            |title: &str, icon: &str| adw::EntryRow::builder().title(title).build().with_icon(icon);
        let combo =
            |title: &str, icon: &str| adw::ComboRow::builder().title(title).build().with_icon(icon);
        let switch = |title: &str, icon: &str| {
            adw::SwitchRow::builder().title(title).build().with_icon(icon)
        };
        let days =
            adw::SpinRow::with_range(0.0, 3650.0, 1.0).with_icon("document-open-recent-symbolic");
        days.set_title(tr("From the last days"));
        days.set_subtitle(tr("0: no limit"));
        let form = Rc::new_cyclic(|weak: &Weak<Self>| Self {
            sender: entry(tr("Sender"), "avatar-default-symbolic"),
            recipient: entry(tr("Recipient"), "mail-send-symbolic"),
            account: combo(tr("Account"), "system-users-symbolic"),
            label: combo(tr("Label"), "user-bookmarks-symbolic"),
            attachments: switch(tr("With attachments"), "mail-attachment-symbolic"),
            unread: switch(tr("Unread messages"), "mail-unread-symbolic"),
            flagged: switch(tr("Starred"), "starred-symbolic"),
            days,
            from: DateRow::new(tr("From the day"), weak),
            to: DateRow::new(tr("Until the day"), weak),
            min_size: SizeRow::new(tr("Larger than (MB)")),
            max_size: SizeRow::new(tr("Smaller than (MB)")),
            trash: switch(tr("Include Trash and Junk"), "user-trash-symbolic"),
            accounts: RefCell::default(),
            labels: RefCell::default(),
            changed: RefCell::default(),
            filling: Cell::new(false),
            pending: RefCell::default(),
        });
        form.fill_choices(accounts, labels, None, None);
        form.clear();

        for row in [&form.sender, &form.recipient] {
            let weak = Rc::downgrade(&form);
            row.connect_changed(move |_| notify(&weak));
        }
        for row in [&form.account, &form.label] {
            let weak = Rc::downgrade(&form);
            row.connect_selected_notify(move |_| notify(&weak));
        }
        for row in [&form.attachments, &form.unread, &form.flagged, &form.trash] {
            let weak = Rc::downgrade(&form);
            row.connect_active_notify(move |_| notify(&weak));
        }
        for row in [&form.days, &form.min_size.row, &form.max_size.row] {
            let weak = Rc::downgrade(&form);
            row.connect_value_notify(move |_| notify(&weak));
        }
        form
    }

    /// Puts the rows on a page.
    pub fn add_to(&self, page: &adw::PreferencesPage) {
        let group = |rows: &[&gtk::Widget]| {
            let g = adw::PreferencesGroup::new();
            for r in rows {
                g.add(*r);
            }
            page.add(&g);
        };
        group(&[
            self.sender.upcast_ref(),
            self.recipient.upcast_ref(),
            self.account.upcast_ref(),
            self.label.upcast_ref(),
        ]);
        group(&[self.from.row.upcast_ref(), self.to.row.upcast_ref(), self.days.upcast_ref()]);
        group(&[
            self.attachments.upcast_ref(),
            self.min_size.row.upcast_ref(),
            self.max_size.row.upcast_ref(),
        ]);
        group(&[self.unread.upcast_ref(), self.flagged.upcast_ref(), self.trash.upcast_ref()]);
    }

    /// Calls `f` a moment after the user changes something.
    pub fn connect_changed(&self, f: impl Fn() + 'static) {
        *self.changed.borrow_mut() = Some(Rc::new(f));
    }

    /// The criteria, without the text of the search.
    pub fn criteria(&self) -> SearchCriteria {
        let pick = |row: &adw::ComboRow| (row.selected() as usize).checked_sub(1);
        let days = self.days.value() as u32;
        SearchCriteria {
            query: String::new(),
            account_id: pick(&self.account)
                .and_then(|i| self.accounts.borrow().get(i).map(|a| a.id)),
            label_id: pick(&self.label).and_then(|i| self.labels.borrow().get(i).map(|l| l.id)),
            unread_only: self.unread.is_active(),
            flagged_only: self.flagged.is_active(),
            attachments_only: self.attachments.is_active(),
            newer_than_days: (days > 0).then_some(days),
            include_trash: self.trash.is_active(),
            sender: self.sender.text().trim().into(),
            recipient: self.recipient.text().trim().into(),
            date_from: self.from.date.get(),
            date_to: self.to.date.get(),
            min_size: self.min_size.get(),
            max_size: self.max_size.get(),
        }
    }

    /// Fills in the form; the text is not part of it.
    pub fn set_criteria(&self, c: &SearchCriteria) {
        let was = self.filling.replace(true);
        self.sender.set_text(&c.sender);
        self.recipient.set_text(&c.recipient);
        let account =
            c.account_id.and_then(|id| self.accounts.borrow().iter().position(|a| a.id == id));
        self.account.set_selected(account.map_or(0, |i| i as u32 + 1));
        let label = c.label_id.and_then(|id| self.labels.borrow().iter().position(|l| l.id == id));
        self.label.set_selected(label.map_or(0, |i| i as u32 + 1));
        self.unread.set_active(c.unread_only);
        self.flagged.set_active(c.flagged_only);
        self.attachments.set_active(c.attachments_only);
        self.days.set_value(f64::from(c.newer_than_days.unwrap_or(0)));
        self.from.set(c.date_from);
        self.to.set(c.date_to);
        self.min_size.set(c.min_size);
        self.max_size.set(c.max_size);
        self.trash.set_active(c.include_trash);
        self.filling.set(was);
    }

    /// What a search without filters looks for: everything, Trash included.
    fn unfiltered() -> SearchCriteria {
        SearchCriteria { include_trash: true, ..Default::default() }
    }

    /// Is anything being filtered?
    pub fn active(&self) -> bool {
        self.criteria() != Self::unfiltered()
    }

    pub fn clear(&self) {
        if let Some(id) = self.pending.take() {
            id.remove();
        }
        self.set_criteria(&Self::unfiltered());
    }

    pub fn describe(&self) -> String {
        let c = self.criteria();
        let mut text = describe(&c, &self.accounts.borrow(), &self.labels.borrow());
        // Searches include Trash unless told otherwise.
        if !c.include_trash {
            let without = tr("without Trash or Junk");
            text = if c == SearchCriteria::default() {
                without.into()
            } else {
                format!("{text} · {without}")
            };
        }
        text
    }

    /// Updates the accounts and labels on offer, keeping the chosen ones.
    pub fn set_choices(&self, accounts: &[Account], labels: &[Label]) {
        if *self.accounts.borrow() == accounts && *self.labels.borrow() == labels {
            return;
        }
        let c = self.criteria();
        self.fill_choices(accounts, labels, c.account_id, c.label_id);
    }

    fn fill_choices(
        &self,
        accounts: &[Account],
        labels: &[Label],
        account: Option<i64>,
        label: Option<i64>,
    ) {
        let was = self.filling.replace(true);
        let fill = |row: &adw::ComboRow, first: &str, names: Vec<&str>, at: Option<usize>| {
            let names: Vec<&str> = std::iter::once(first).chain(names).collect();
            row.set_model(Some(&gtk::StringList::new(&names)));
            row.set_selected(at.map_or(0, |i| i as u32 + 1));
        };
        *self.accounts.borrow_mut() = accounts.to_vec();
        *self.labels.borrow_mut() = labels.to_vec();
        fill(
            &self.account,
            tr("All"),
            accounts.iter().map(|a| a.email.as_str()).collect(),
            account.and_then(|id| accounts.iter().position(|a| a.id == id)),
        );
        fill(
            &self.label,
            tr("Any"),
            labels.iter().map(|l| l.name.as_str()).collect(),
            label.and_then(|id| labels.iter().position(|l| l.id == id)),
        );
        self.filling.set(was);
    }
}

fn notify(form: &Weak<FilterForm>) {
    let Some(f) = form.upgrade() else { return };
    if f.filling.get() || f.changed.borrow().is_none() {
        return;
    }
    if let Some(id) = f.pending.take() {
        id.remove();
    }
    let weak = form.clone();
    let id = glib::timeout_add_local_once(Duration::from_millis(200), move || {
        let Some(f) = weak.upgrade() else { return };
        f.pending.take();
        let changed = f.changed.borrow().clone();
        if let Some(changed) = changed {
            changed();
        }
    });
    f.pending.replace(Some(id));
}

/// Row with a day, or none.
struct DateRow {
    row: adw::ActionRow,
    clear: gtk::Button,
    date: Rc<Cell<Option<NaiveDate>>>,
}

fn date_text(d: NaiveDate) -> String {
    d.format("%d/%m/%Y").to_string()
}

fn show_date(row: &adw::ActionRow, clear: &gtk::Button, date: Option<NaiveDate>) {
    row.set_subtitle(&date.map(date_text).unwrap_or_else(|| tr("Any").into()));
    clear.set_visible(date.is_some());
}

impl DateRow {
    fn new(title: &str, form: &Weak<FilterForm>) -> Self {
        let calendar = gtk::Calendar::new();
        let popover = gtk::Popover::builder().child(&calendar).build();
        let choose = gtk::MenuButton::builder()
            .icon_name("x-office-calendar-symbolic")
            .tooltip_text(tr("Choose a day"))
            .css_classes(["flat"])
            .valign(gtk::Align::Center)
            .popover(&popover)
            .build();
        let clear = gtk::Button::builder()
            .icon_name("edit-clear-symbolic")
            .tooltip_text(tr("Any day"))
            .css_classes(["flat"])
            .valign(gtk::Align::Center)
            .build();
        let row = adw::ActionRow::builder()
            .title(title)
            .activatable_widget(&choose)
            .build()
            .with_icon("x-office-calendar-symbolic");
        row.add_suffix(&clear);
        row.add_suffix(&choose);
        let date = Rc::new(Cell::new(None));
        show_date(&row, &clear, None);

        // The calendar starts at the chosen day, without that counting as choosing it.
        let opening = Rc::new(Cell::new(false));
        {
            let (calendar, date, opening) = (calendar.clone(), date.clone(), opening.clone());
            popover.connect_show(move |_| {
                let day: Option<NaiveDate> = date.get();
                let day = day.unwrap_or_else(|| chrono::Local::now().date_naive());
                let (y, m, d) = (day.year(), day.month() as i32, day.day() as i32);
                if let Ok(day) = glib::DateTime::from_local(y, m, d, 12, 0, 0.0) {
                    opening.set(true);
                    calendar.select_day(&day);
                    opening.set(false);
                }
            });
        }
        let take: Callback = {
            // The row owns all of this: with strong references it would never be freed.
            let (row, clear, popover) = (row.downgrade(), clear.downgrade(), popover.downgrade());
            let (calendar, date, form) = (calendar.downgrade(), date.clone(), form.clone());
            Rc::new(move || {
                let Some(c) = calendar.upgrade() else { return };
                let d = c.date();
                let (y, m, d) = (d.year(), d.month() as u32, d.day_of_month() as u32);
                date.set(NaiveDate::from_ymd_opt(y, m, d));
                if let (Some(row), Some(clear)) = (row.upgrade(), clear.upgrade()) {
                    show_date(&row, &clear, date.get());
                }
                if let Some(p) = popover.upgrade() {
                    p.popdown();
                }
                notify(&form);
            })
        };
        // The calendar says nothing when the day it already marks is clicked, such as today.
        let click =
            gtk::GestureClick::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        let take_marked = take.clone();
        click.connect_pressed(move |g, _, x, y| {
            let at = g.widget().and_then(|w| w.pick(x, y, gtk::PickFlags::DEFAULT));
            if at.is_some_and(|w| {
                w.has_css_class("day-number") && w.state_flags().contains(gtk::StateFlags::SELECTED)
            }) {
                take_marked();
            }
        });
        calendar.add_controller(click);
        calendar.connect_day_selected(move |_| {
            if !opening.get() {
                take();
            }
        });
        {
            let (weak, date, form) = (row.downgrade(), date.clone(), form.clone());
            clear.connect_clicked(move |b| {
                date.set(None);
                if let Some(row) = weak.upgrade() {
                    show_date(&row, b, None);
                }
                notify(&form);
            });
        }
        Self { row, clear, date }
    }

    fn set(&self, date: Option<NaiveDate>) {
        self.date.set(date);
        show_date(&self.row, &self.clear, date);
    }
}

/// Row with a size in megabytes; 0 is no limit.
struct SizeRow {
    row: adw::SpinRow,
    /// The size it was filled in with, in bytes: the row rounds it, and saving a folder without
    /// touching it must not change it.
    original: Cell<Option<i64>>,
}

impl SizeRow {
    fn new(title: &str) -> Self {
        let row = adw::SpinRow::with_range(0.0, 1000.0, 1.0).with_icon("drive-harddisk-symbolic");
        row.set_digits(1);
        row.set_title(title);
        row.set_subtitle(tr("0: no limit"));
        Self { row, original: Cell::new(None) }
    }

    fn rounded(&self, bytes: Option<i64>) -> f64 {
        let mb = bytes.unwrap_or(0) as f64 / MB;
        ((mb * 10.0).round() / 10.0).clamp(0.0, 1000.0)
    }

    fn set(&self, bytes: Option<i64>) {
        self.original.set(bytes);
        self.row.set_value(self.rounded(bytes));
    }

    fn get(&self) -> Option<i64> {
        let value = self.row.value();
        if (value - self.rounded(self.original.get())).abs() < 0.05 {
            return self.original.get();
        }
        (value > 0.0).then(|| (value * MB).round() as i64)
    }
}

/// Button that opens the filters.
pub fn button(form: &FilterForm) -> gtk::MenuButton {
    let page = adw::PreferencesPage::new();
    form.add_to(&page);
    page.set_size_request(380, 460);
    let popover = gtk::Popover::builder().child(&page).build();
    gtk::MenuButton::builder()
        .label(tr("Filters"))
        .tooltip_text(tr("Filter by sender, recipient, date, attachments, size, label or account"))
        .popover(&popover)
        .css_classes(["flat"])
        .build()
}

/// Strip with the filters in use and a button to remove them.
pub struct FilterBar {
    pub area: gtk::Box,
    pub clear: gtk::Button,
    text: gtk::Label,
}

impl FilterBar {
    pub fn new() -> Self {
        let text = gtk::Label::builder()
            .xalign(0.0)
            .hexpand(true)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .css_classes(["caption"])
            .build();
        let clear = gtk::Button::builder()
            .icon_name("edit-clear-all-symbolic")
            .tooltip_text(tr("Remove the filters"))
            .css_classes(["flat"])
            .valign(gtk::Align::Center)
            .build();
        let area = gtk::Box::builder().spacing(6).visible(false).build();
        area.append(&text);
        area.append(&clear);
        Self { area, clear, text }
    }

    pub fn show(&self, filters: Option<String>) {
        self.area.set_visible(filters.is_some());
        self.text.set_label(&filters.unwrap_or_default());
    }
}

/// Summary of the criteria on one line.
pub fn describe(c: &SearchCriteria, accounts: &[Account], labels: &[Label]) -> String {
    let mut parts = Vec::new();
    if !c.query.is_empty() {
        parts.push(format!("“{}”", c.query));
    }
    if !c.sender.is_empty() {
        parts.push(trf!("from {}", c.sender));
    }
    if !c.recipient.is_empty() {
        parts.push(trf!("to {}", c.recipient));
    }
    if let Some(a) = c.account_id.and_then(|id| accounts.iter().find(|a| a.id == id)) {
        parts.push(trf!("account {}", a.email));
    }
    if let Some(l) = c.label_id.and_then(|id| labels.iter().find(|l| l.id == id)) {
        parts.push(trf!("label {}", l.name));
    }
    if let Some(d) = c.date_from {
        parts.push(trf!("since {}", date_text(d)));
    }
    if let Some(d) = c.date_to {
        parts.push(trf!("until {}", date_text(d)));
    }
    if let Some(d) = c.newer_than_days {
        parts.push(trf!("last {d} days", d = d));
    }
    if c.attachments_only {
        parts.push(tr("with attachments").into());
    }
    let size = |n: i64| glib::format_size(n.max(0) as u64);
    if let Some(n) = c.min_size {
        parts.push(trf!("larger than {}", size(n)));
    }
    if let Some(n) = c.max_size {
        parts.push(trf!("smaller than {}", size(n)));
    }
    if c.unread_only {
        parts.push(tr("unread").into());
    }
    if c.flagged_only {
        parts.push(tr("starred").into());
    }
    if parts.is_empty() { tr("All messages").into() } else { parts.join(" · ") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describes_the_criteria() {
        let c = SearchCriteria {
            sender: "ana".into(),
            date_from: NaiveDate::from_ymd_opt(2026, 12, 1),
            attachments_only: true,
            ..Default::default()
        };
        assert_eq!(describe(&c, &[], &[]), "from ana · since 01/12/2026 · with attachments");
        assert_eq!(describe(&SearchCriteria::default(), &[], &[]), "All messages");
    }
}
