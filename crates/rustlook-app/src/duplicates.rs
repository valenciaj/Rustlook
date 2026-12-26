// SPDX-License-Identifier: GPL-3.0-or-later
//! Reviews the contacts that look duplicated, one set at a time: it shows the result before
//! merging anything.

use crate::icons::RowIcon;
use adw::prelude::*;
use gtk::glib;
use rustlook_core::{Contact, CustomField, DuplicateReason, DuplicateSet};
use rustlook_i18n::{tr, trf};
use rustlook_service::Service;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

struct Review {
    service: Arc<Service>,
    sets: Vec<DuplicateSet>,
    current: Cell<usize>,
    /// Contacts of the set on screen, whether each one is included, and which one is kept.
    contacts: RefCell<Vec<Contact>>,
    included: RefCell<Vec<bool>>,
    keep: Cell<usize>,
    dialog: adw::Dialog,
    title: adw::WindowTitle,
    people: gtk::Box,
    result: gtk::Box,
    merge: gtk::Button,
    toasts: adw::ToastOverlay,
    changed: Box<dyn Fn()>,
}

/// Opens the review. `changed` is called after each merge.
pub fn present(
    parent: &impl IsA<gtk::Widget>,
    service: &Arc<Service>,
    changed: impl Fn() + 'static,
) {
    let sets = service.store().duplicate_contacts().unwrap_or_default();
    if sets.is_empty() {
        return;
    }
    let title = adw::WindowTitle::new(tr("Duplicate contacts"), "");
    let header = adw::HeaderBar::builder().title_widget(&title).build();
    let column = |spacing| gtk::Box::new(gtk::Orientation::Vertical, spacing);
    let (people, result) = (column(0), column(12));
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    content.append(&people);
    content.append(&result);
    let different = gtk::Button::builder().label(tr("They are different people")).build();
    let skip =
        gtk::Button::builder().label(tr("Skip")).hexpand(true).halign(gtk::Align::End).build();
    let merge = gtk::Button::builder().label(tr("Merge")).css_classes(["suggested-action"]).build();
    let bar = gtk::Box::builder()
        .spacing(6)
        .margin_top(6)
        .margin_bottom(6)
        .margin_start(12)
        .margin_end(12)
        .build();
    for b in [&different, &skip, &merge] {
        bar.append(b);
    }
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.add_bottom_bar(&bar);
    view.set_content(Some(
        &gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&content)
            .vexpand(true)
            .build(),
    ));
    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(&view));
    let dialog = adw::Dialog::builder()
        .title(tr("Duplicate contacts"))
        .content_width(560)
        .content_height(680)
        .child(&toasts)
        .build();
    let review = Rc::new(Review {
        service: service.clone(),
        sets,
        current: Cell::new(0),
        contacts: RefCell::default(),
        included: RefCell::default(),
        keep: Cell::new(0),
        dialog: dialog.clone(),
        title,
        people,
        result,
        merge: merge.clone(),
        toasts,
        changed: Box::new(changed),
    });
    {
        let r = review.clone();
        skip.connect_clicked(move |_| r.next());
    }
    {
        let r = review.clone();
        different.connect_clicked(move |_| {
            let ids: Vec<i64> = r.contacts.borrow().iter().map(|c| c.id).collect();
            let res = r.service.store().mark_contacts_different(&ids);
            r.done(res.map_err(|e| e.to_string()));
        });
    }
    {
        let r = review.clone();
        merge.connect_clicked(move |_| {
            let res = r.service.store().merge_contacts(&r.chosen());
            r.done(res.map(|_| ()).map_err(|e| e.to_string()));
        });
    }
    review.show();
    dialog.present(Some(parent));
}

impl Review {
    fn done(self: &Rc<Self>, res: Result<(), String>) {
        match res {
            Ok(()) => {
                (self.changed)();
                self.next();
            }
            Err(e) => self.toasts.add_toast(adw::Toast::new(&e)),
        }
    }

    fn next(self: &Rc<Self>) {
        self.current.set(self.current.get() + 1);
        self.show();
    }

    /// The included contacts, the one to keep first.
    fn chosen(&self) -> Vec<i64> {
        let (contacts, included) = (self.contacts.borrow(), self.included.borrow());
        let keep = self.keep.get();
        let rest = (0..contacts.len()).filter(|&i| i != keep && included[i]);
        std::iter::once(keep).chain(rest).map(|i| contacts[i].id).collect()
    }

    /// Shows the current set, or closes after the last one.
    fn show(self: &Rc<Self>) {
        let Some(set) = self.sets.get(self.current.get()) else {
            self.dialog.close();
            return;
        };
        let contacts: Vec<Contact> = {
            let store = self.service.store();
            set.contact_ids.iter().filter_map(|id| store.contact(*id).ok()).collect()
        };
        // They changed or were deleted meanwhile.
        if contacts.len() < 2 {
            return self.next();
        }
        self.title.set_subtitle(&trf!(
            "{n} of {total}",
            n = self.current.get() + 1,
            total = self.sets.len()
        ));
        clear(&self.people);
        *self.included.borrow_mut() = vec![true; contacts.len()];
        // By default, the most complete one.
        let filled = |c: &Contact| {
            let k = &c.contact;
            let full_name = k.full_name.trim().contains(' ');
            k.emails.len()
                + k.phones.len()
                + k.custom.len()
                + usize::from(!k.notes.is_empty())
                + 2 * usize::from(full_name)
        };
        let best = (0..contacts.len()).rev().max_by_key(|&i| filled(&contacts[i])).unwrap_or(0);
        self.keep.set(best);

        let books = self.service.store().address_books().unwrap_or_default();
        let reasons: Vec<&str> = set
            .reasons
            .iter()
            .map(|r| match r {
                DuplicateReason::Email => tr("same email address"),
                DuplicateReason::Name => tr("same name"),
                DuplicateReason::Phone => tr("same phone"),
            })
            .collect();
        let group = adw::PreferencesGroup::builder()
            .title(tr("Are they the same person?"))
            .description(trf!(
                "They have the {}. Untick anyone who is not, and choose which card to keep.",
                reasons.join(", ")
            ))
            .build();
        let mut first: Option<gtk::CheckButton> = None;
        for (i, c) in contacts.iter().enumerate() {
            let k = &c.contact;
            let title = if k.full_name.is_empty() { tr("No name") } else { &k.full_name };
            let book = books.iter().find(|b| b.id == k.address_book_id);
            let details: Vec<String> = k
                .emails
                .iter()
                .chain(&k.phones)
                .cloned()
                .chain(book.map(|b| b.name.clone()))
                .collect();
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(title))
                .subtitle(glib::markup_escape_text(&details.join(" · ")))
                .build();
            let include = gtk::CheckButton::builder()
                .active(true)
                .valign(gtk::Align::Center)
                .tooltip_text(tr("Merge this one too"))
                .build();
            row.add_prefix(&include);
            let keep = gtk::CheckButton::builder()
                .label(tr("Keep"))
                .valign(gtk::Align::Center)
                .active(i == best)
                .build();
            match &first {
                Some(f) => keep.set_group(Some(f)),
                None => first = Some(keep.clone()),
            }
            row.add_suffix(&keep);
            {
                let (r, keep) = (Rc::downgrade(self), keep.clone());
                include.connect_toggled(move |b| {
                    let Some(r) = r.upgrade() else { return };
                    r.included.borrow_mut()[i] = b.is_active();
                    keep.set_sensitive(b.is_active());
                    r.refresh_result();
                });
            }
            {
                let r = Rc::downgrade(self);
                // The kept one is always included.
                include.set_sensitive(i != best);
                keep.connect_toggled(move |b| {
                    include.set_sensitive(!b.is_active());
                    let Some(r) = r.upgrade() else { return };
                    if b.is_active() {
                        r.keep.set(i);
                        r.refresh_result();
                    }
                });
            }
            group.add(&row);
        }
        self.people.append(&group);
        *self.contacts.borrow_mut() = contacts;
        self.refresh_result();
    }

    fn refresh_result(&self) {
        clear(&self.result);
        let ids = self.chosen();
        self.merge.set_sensitive(ids.len() > 1);
        if ids.len() < 2 {
            return;
        }
        let p = match self.service.preview_merge(&ids) {
            Ok(p) => p,
            Err(e) => {
                self.merge.set_sensitive(false);
                self.toasts.add_toast(adw::Toast::new(&e.to_string()));
                return;
            }
        };
        let c = &p.merged.contact;
        let group = adw::PreferencesGroup::builder().title(tr("Result")).build();
        let row = |icon: &str, title: &str, value: &str| {
            if !value.trim().is_empty() {
                let row = adw::ActionRow::builder()
                    .title(glib::markup_escape_text(title))
                    .subtitle(glib::markup_escape_text(value.trim()))
                    .css_classes(["property"])
                    .build();
                group.add(&row.with_icon(icon));
            }
        };
        row("avatar-default-symbolic", tr("Name"), &c.full_name);
        row("x-office-address-book-symbolic", tr("Organisation"), &c.organization);
        row("mail-unread-symbolic", tr("Emails"), &c.emails.join("\n"));
        row("phone-symbolic", tr("Phones"), &c.phones.join("\n"));
        row("user-bookmarks-symbolic", tr("Categories"), &c.categories.join(", "));
        for CustomField { label, value } in &c.custom {
            row("text-x-generic-symbolic", label, value);
        }
        row("document-edit-symbolic", tr("Notes"), &c.notes);
        self.result.append(&group);

        let mut warnings = Vec::new();
        if !p.merged.discarded.is_empty() {
            warnings.push(trf!("Not kept: {}.", p.merged.discarded.join(", ")));
        }
        if !p.deleted_from.is_empty() {
            warnings.push(trf!(
                "The other cards are also deleted from {}. What Rustlook does not show, such as their photo or postal address, is lost.",
                p.deleted_from.join(", ")
            ));
        }
        if p.too_many_emails {
            warnings.push(tr("Microsoft 365 only keeps the first three addresses.").to_string());
        }
        warnings.push(tr("Merging cannot be undone.").to_string());
        self.result.append(
            &gtk::Label::builder()
                .label(warnings.join("\n"))
                .wrap(true)
                .xalign(0.0)
                .css_classes(["dim-label"])
                .build(),
        );
    }
}

fn clear(b: &gtk::Box) {
    while let Some(w) = b.first_child() {
        b.remove(&w);
    }
}
