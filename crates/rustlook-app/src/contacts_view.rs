// SPDX-License-Identifier: GPL-3.0-or-later
//! Contacts view: searchable list of groups and contacts on the left and editable card on the
//! right.

use crate::contact_groups::{self, GroupCard};
use crate::icons::RowIcon;
use crate::palette::{self, Item};
use crate::pim_files::{self, Kind};
use crate::shortcuts::{self, Command};
use adw::prelude::*;
use rustlook_core::{Address, Contact, ContactGroup, CustomField, NewContact};
use rustlook_i18n::{tr, trf};
use rustlook_service::Service;
use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

const LIST_LIMIT: usize = 500;

struct ContactsView {
    service: Arc<Service>,
    list: gtk::ListBox,
    search: gtk::SearchEntry,
    /// Shows only one category; hidden if there are none. The first item is "all".
    category: gtk::DropDown,
    categories: RefCell<Vec<String>>,
    duplicates: adw::Banner,
    /// The groups come first in the list, then the contacts.
    groups: RefCell<Vec<ContactGroup>>,
    shown: RefCell<Vec<Contact>>,
    /// Contact open in the card (`None` = new).
    current: Cell<Option<i64>>,
    /// As the form showed it when it was opened.
    original: RefCell<NewContact>,
    form: Rc<Form>,
    contact_page: adw::NavigationPage,
    group_card: OnceCell<Rc<GroupCard>>,
    toasts: adw::ToastOverlay,
    split: adw::NavigationSplitView,
}

struct Form {
    title: adw::WindowTitle,
    name: adw::EntryRow,
    org: adw::EntryRow,
    emails: adw::EntryRow,
    phones: adw::EntryRow,
    categories: adw::EntryRow,
    /// The contact's categories as they were shown: one can have commas.
    shown_categories: RefCell<Vec<String>>,
    custom: adw::PreferencesGroup,
    custom_rows: RefCell<Vec<(String, adw::EntryRow)>>,
    new_field: adw::EntryRow,
    notes: gtk::TextBuffer,
    delete: gtk::Button,
    write: gtk::Button,
}

impl Form {
    fn categories(&self) -> Vec<String> {
        let text = self.categories.text();
        let shown = self.shown_categories.borrow();
        if text == shown.join(", ") { shown.clone() } else { split_list(&text) }
    }

    fn custom(&self) -> Vec<CustomField> {
        let rows = self.custom_rows.borrow();
        rows.iter()
            .map(|(label, row)| CustomField { label: label.clone(), value: row.text().into() })
            .collect()
    }

    fn set_custom(self: &Rc<Self>, fields: &[CustomField]) {
        for (_, row) in self.custom_rows.take() {
            self.custom.remove(&row);
        }
        for f in fields {
            self.add_field(&f.label, &f.value);
        }
        self.new_field.set_text("");
    }

    fn add_field(self: &Rc<Self>, label: &str, value: &str) -> adw::EntryRow {
        let row = adw::EntryRow::builder()
            .title(gtk::glib::markup_escape_text(label))
            .text(value)
            .build()
            .with_icon("text-x-generic-symbolic");
        let remove = gtk::Button::builder()
            .icon_name("window-close-symbolic")
            .tooltip_text(tr("Remove field"))
            .valign(gtk::Align::Center)
            .css_classes(["flat", "circular"])
            .build();
        row.add_suffix(&remove);
        let (form, r) = (Rc::downgrade(self), row.downgrade());
        remove.connect_clicked(move |_| {
            let (Some(form), Some(row)) = (form.upgrade(), r.upgrade()) else { return };
            form.custom_rows.borrow_mut().retain(|(_, r)| *r != row);
            form.custom.remove(&row);
        });
        // The row to add another one stays last.
        self.custom.remove(&self.new_field);
        self.custom.add(&row);
        self.custom.add(&self.new_field);
        self.custom_rows.borrow_mut().push((label.to_string(), row.clone()));
        row
    }

    /// Adds the field whose name has been typed.
    fn add_typed_field(self: &Rc<Self>) {
        let label = self.new_field.text().trim().to_string();
        if !label.is_empty() {
            self.new_field.set_text("");
            self.add_field(&label, "").grab_focus();
        }
    }
}

fn split_list(s: &str) -> Vec<String> {
    s.split([',', ';']).map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()
}

/// Are these the same category?
fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

impl ContactsView {
    fn refresh_list(self: &Rc<Self>) {
        let q = self.search.text().to_string();
        let category = self.chosen_category();
        let limit = if category.is_some() { usize::MAX >> 1 } else { LIST_LIMIT };
        let mut contacts = self.service.store().search_contacts(&q, limit).unwrap_or_default();
        if let Some(c) = &category {
            contacts.retain(|k| k.contact.categories.iter().any(|x| same(x, c)));
            contacts.truncate(LIST_LIMIT);
        }
        let typed = q.trim().to_lowercase();
        let mut groups = self.service.store().contact_groups().unwrap_or_default();
        // A group has no category.
        groups.retain(|g| category.is_none() && g.group.name.to_lowercase().contains(&typed));
        while let Some(row) = self.list.row_at_index(0) {
            self.list.remove(&row);
        }
        for g in &groups {
            let row = adw::ActionRow::builder()
                .title(gtk::glib::markup_escape_text(&g.group.name).as_str())
                .subtitle(contact_groups::count(g))
                .build();
            let avatar = adw::Avatar::new(32, Some(&g.group.name), false);
            avatar.set_icon_name(Some("system-users-symbolic"));
            row.add_prefix(&avatar);
            self.list.append(&row);
        }
        *self.groups.borrow_mut() = groups;
        let mut avatars = Vec::new();
        for c in &contacts {
            let k = &c.contact;
            let title =
                if k.full_name.is_empty() { k.emails[0].clone() } else { k.full_name.clone() };
            let row = adw::ActionRow::builder()
                .title(gtk::glib::markup_escape_text(&title).as_str())
                .subtitle(gtk::glib::markup_escape_text(&k.emails.join(", ")).as_str())
                .build();
            let avatar = adw::Avatar::new(32, Some(&title), true);
            row.add_prefix(&avatar);
            avatars.push((c.id, avatar));
            self.list.append(&row);
        }
        crate::avatars::show_contacts(&self.service, avatars);
        *self.shown.borrow_mut() = contacts;
        self.list.invalidate_headers();
    }

    /// "Groups" and "Contacts" above each part of the list, if there are groups.
    fn header(&self, row: &gtk::ListBoxRow) {
        let groups = self.groups.borrow().len() as i32;
        let title = match row.index() {
            _ if groups == 0 => None,
            0 => Some(tr("Groups")),
            i if i == groups => Some(tr("Contacts")),
            _ => None,
        };
        let label = title.map(|t| {
            gtk::Label::builder()
                .label(t)
                .xalign(0.0)
                .margin_start(12)
                .margin_top(6)
                .margin_bottom(6)
                .css_classes(["heading", "dim-label"])
                .build()
        });
        row.set_header(label.as_ref());
    }

    fn show(&self, page: &adw::NavigationPage) {
        // Setting the page that is already there is an error.
        if self.split.content().as_ref() != Some(page) {
            self.split.set_content(Some(page));
        }
        self.split.set_show_content(true);
    }

    fn open_group(&self, g: Option<&ContactGroup>) {
        let Some(card) = self.group_card.get() else { return };
        self.show(&card.page);
        card.open(g);
    }

    fn chosen_category(&self) -> Option<String> {
        let i = (self.category.selected() as usize).checked_sub(1)?;
        self.categories.borrow().get(i).cloned()
    }

    /// After something changes: the list, the categories to choose from and the duplicates.
    fn refresh(self: &Rc<Self>) {
        let categories = self.service.store().contact_categories().unwrap_or_default();
        if categories != *self.categories.borrow() {
            let chosen = self.chosen_category();
            let mut names = vec![tr("All categories")];
            names.extend(categories.iter().map(String::as_str));
            let model = gtk::StringList::new(&names);
            let i = chosen.and_then(|c| categories.iter().position(|x| same(x, &c)));
            self.category.set_visible(!categories.is_empty());
            *self.categories.borrow_mut() = categories;
            self.category.set_model(Some(&model));
            self.category.set_selected(i.map_or(0, |i| i as u32 + 1));
        }
        let n = self.service.store().duplicate_contacts().map_or(0, |d| d.len());
        self.duplicates.set_title(&match n {
            1 => tr("There may be a duplicate contact").to_string(),
            n => trf!("There may be {n} duplicate contacts", n = n),
        });
        self.duplicates.set_revealed(n > 0);
        self.refresh_list();
    }

    fn open(&self, c: Option<&Contact>) {
        let f = &self.form;
        self.current.set(c.map(|c| c.id));
        let k = c.map(|c| c.contact.clone()).unwrap_or_default();
        self.original.replace(k.clone());
        f.title.set_title(if c.is_some() { tr("Contact") } else { tr("New contact") });
        f.name.set_text(&k.full_name);
        f.org.set_text(&k.organization);
        f.emails.set_text(&k.emails.join(", "));
        f.phones.set_text(&k.phones.join(", "));
        f.notes.set_text(&k.notes);
        f.categories.set_text(&k.categories.join(", "));
        *f.shown_categories.borrow_mut() = k.categories;
        f.set_custom(&k.custom);
        f.delete.set_visible(c.is_some());
        f.write.set_sensitive(!k.emails.is_empty());
        self.show(&self.contact_page);
    }

    fn save(self: &Rc<Self>) {
        let f = &self.form;
        let book = match self.service.store().address_books() {
            Ok(b) if !b.is_empty() => b[0].id,
            _ => return self.toast(tr("There is no address book.")),
        };
        let existing = self.current.get().and_then(|id| self.service.store().contact(id).ok());
        let new = NewContact {
            address_book_id: existing.as_ref().map_or(book, |c| c.contact.address_book_id),
            uid: existing.map(|c| c.contact.uid).unwrap_or_default(),
            full_name: f.name.text().trim().to_string(),
            emails: split_list(&f.emails.text()),
            phones: split_list(&f.phones.text()),
            organization: f.org.text().trim().to_string(),
            notes: f.notes.text(&f.notes.start_iter(), &f.notes.end_iter(), false).to_string(),
            categories: f.categories(),
            custom: f.custom(),
        };
        let res = match self.current.get() {
            Some(id) => self.service.store().save_contact_form(id, &self.original.borrow(), &new),
            None => self.service.store().add_contact(&new),
        };
        match res {
            Ok(c) => {
                self.current.set(Some(c.id));
                f.categories.set_text(&c.contact.categories.join(", "));
                *f.shown_categories.borrow_mut() = c.contact.categories.clone();
                f.set_custom(&c.contact.custom);
                self.original.replace(c.contact.clone());
                f.delete.set_visible(true);
                f.write.set_sensitive(!c.contact.emails.is_empty());
                f.title.set_title(tr("Contact"));
                self.refresh();
                self.toast(tr("Contact saved"));
            }
            Err(e) => self.toast(&e.to_string()),
        }
    }

    fn toast(&self, m: &str) {
        self.toasts.add_toast(adw::Toast::new(m));
    }
}

/// `compose` opens the composer with the given recipients.
pub fn build(service: &Arc<Service>, compose: impl Fn(Vec<Address>) + 'static) -> gtk::Widget {
    let list = gtk::ListBox::builder().css_classes(["navigation-sidebar"]).build();
    let search = gtk::SearchEntry::builder()
        .placeholder_text(tr("Search contacts"))
        .margin_top(6)
        .margin_start(6)
        .margin_end(6)
        .margin_bottom(6)
        .build();
    let add = gtk::Button::builder().icon_name("list-add-symbolic").build();
    shortcuts::tooltip(&add, tr("New contact"), Command::New);
    let side_header = adw::HeaderBar::new();
    side_header.pack_end(&add);
    let add_group = gtk::Button::builder()
        .icon_name("system-users-symbolic")
        .tooltip_text(tr("New group"))
        .build();
    side_header.pack_end(&add_group);
    let side_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let category = gtk::DropDown::builder()
        .tooltip_text(tr("Show one category"))
        .margin_start(6)
        .margin_end(6)
        .margin_bottom(6)
        .visible(false)
        .build();
    let duplicates = adw::Banner::builder().button_label(tr("Review")).build();
    side_box.append(&duplicates);
    side_box.append(&search);
    side_box.append(&category);
    side_box.append(&gtk::ScrolledWindow::builder().child(&list).vexpand(true).build());
    let side = adw::ToolbarView::new();
    side.add_top_bar(&side_header);
    side.set_content(Some(&side_box));
    let side_page = adw::NavigationPage::builder().title(tr("Contacts")).child(&side).build();

    // Card.
    let form = Rc::new(Form {
        title: adw::WindowTitle::new(tr("Contact"), ""),
        name: adw::EntryRow::builder().title(tr("Name")).build(),
        org: adw::EntryRow::builder().title(tr("Organisation")).build(),
        emails: adw::EntryRow::builder().title(tr("Emails (comma-separated)")).build(),
        phones: adw::EntryRow::builder().title(tr("Phones (comma-separated)")).build(),
        categories: adw::EntryRow::builder().title(tr("Categories (comma-separated)")).build(),
        shown_categories: RefCell::default(),
        custom: adw::PreferencesGroup::builder().title(tr("Custom fields")).build(),
        custom_rows: RefCell::default(),
        new_field: adw::EntryRow::builder()
            .title(tr("Name of a new field"))
            .build()
            .with_icon("text-x-generic-symbolic"),
        notes: gtk::TextBuffer::new(None),
        delete: gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text(tr("Delete contact"))
            .css_classes(["destructive-action"])
            .visible(false)
            .build(),
        write: gtk::Button::builder()
            .icon_name("mail-message-new-symbolic")
            .tooltip_text(tr("Write an email"))
            .sensitive(false)
            .build(),
    });
    form.custom.add(&form.new_field);
    let add_field = gtk::Button::builder()
        .icon_name("list-add-symbolic")
        .tooltip_text(tr("Add field"))
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    form.new_field.add_suffix(&add_field);
    {
        let f = Rc::downgrade(&form);
        form.new_field.connect_entry_activated(move |_| {
            if let Some(f) = f.upgrade() {
                f.add_typed_field()
            }
        });
        let f = Rc::downgrade(&form);
        add_field.connect_clicked(move |_| {
            if let Some(f) = f.upgrade() {
                f.add_typed_field()
            }
        });
    }
    let page = adw::PreferencesPage::new();
    let group = adw::PreferencesGroup::new();
    for r in [&form.name, &form.org, &form.emails, &form.phones, &form.categories] {
        group.add(r);
    }
    page.add(&group);
    page.add(&form.custom);
    let notes_group = adw::PreferencesGroup::builder().title(tr("Notes")).build();
    notes_group.add(
        &gtk::TextView::builder()
            .buffer(&form.notes)
            .wrap_mode(gtk::WrapMode::WordChar)
            .height_request(100)
            .top_margin(8)
            .bottom_margin(8)
            .left_margin(8)
            .right_margin(8)
            .css_classes(["card"])
            .build(),
    );
    page.add(&notes_group);
    let save = gtk::Button::builder().label(tr("Save")).css_classes(["suggested-action"]).build();
    let content_header = adw::HeaderBar::builder().title_widget(&form.title).build();
    content_header.pack_end(&save);
    content_header.pack_end(&form.write);
    content_header.pack_start(&form.delete);
    let content = adw::ToolbarView::new();
    content.add_top_bar(&content_header);
    content.set_content(Some(&page));
    let content_page = adw::NavigationPage::builder().title(tr("Contact")).child(&content).build();
    let split = adw::NavigationSplitView::builder()
        .sidebar(&side_page)
        .content(&content_page)
        .min_sidebar_width(280.0)
        .build();
    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(&split));

    let view = Rc::new(ContactsView {
        service: service.clone(),
        list: list.clone(),
        search: search.clone(),
        category: category.clone(),
        categories: RefCell::default(),
        duplicates: duplicates.clone(),
        groups: RefCell::default(),
        shown: RefCell::default(),
        current: Cell::new(None),
        original: RefCell::default(),
        form,
        contact_page: content_page,
        group_card: OnceCell::new(),
        toasts: toasts.clone(),
        split,
    });
    let compose: Rc<dyn Fn(Vec<Address>)> = Rc::new(compose);
    {
        let (v, v2) = (Rc::downgrade(&view), Rc::downgrade(&view));
        let changed = move |saved: bool| {
            let Some(v) = v.upgrade() else { return };
            v.refresh_list();
            if !saved {
                v.open(None);
            }
            v.toast(if saved { tr("Group saved") } else { tr("Group deleted") });
        };
        let toast = move |m: &str| {
            if let Some(v) = v2.upgrade() {
                v.toast(m)
            }
        };
        let _ = view.group_card.set(GroupCard::new(service, compose.clone(), changed, toast));
    }
    {
        let v = Rc::downgrade(&view);
        list.set_header_func(move |row, _| {
            if let Some(v) = v.upgrade() {
                v.header(row)
            }
        });
    }

    {
        let v = view.clone();
        search.connect_search_changed(move |_| v.refresh_list());
    }
    {
        let v = view.clone();
        category.connect_selected_notify(move |_| v.refresh_list());
    }
    {
        let v = view.clone();
        let review = move |b: &adw::Banner| {
            let v2 = v.clone();
            crate::duplicates::present(b, &v.service, move || {
                // The card on screen may have changed or no longer exist.
                if let Some(id) = v2.current.get()
                    && v2.split.content().as_ref() == Some(&v2.contact_page)
                {
                    let c = v2.service.store().contact(id).ok();
                    v2.open(c.as_ref());
                }
                v2.refresh();
            });
        };
        let (b, r) = (duplicates.downgrade(), Rc::new(review));
        let run = r.clone();
        duplicates.connect_button_clicked(move |b| run(b));
        // Only when there are some, as the banner.
        palette::provide(&duplicates, move || {
            let Some(shown) = b.upgrade().filter(|b| b.is_mapped() && b.is_revealed()) else {
                return Vec::new();
            };
            let (b, r) = (shown.downgrade(), r.clone());
            let run = move || b.upgrade().inspect(|b| r(b)).is_some();
            let title = shown.title().to_string();
            vec![Item::new("edit-copy-symbolic", title, tr("Contacts").into(), run)]
        });
    }
    {
        let v = view.clone();
        list.connect_row_selected(move |_, row| {
            let Some(row) = row else { return };
            let i = row.index() as usize;
            let group = v.groups.borrow().get(i).cloned();
            if group.is_some() {
                return v.open_group(group.as_ref());
            }
            let c = v.shown.borrow().get(i - v.groups.borrow().len()).cloned();
            v.open(c.as_ref());
        });
    }
    {
        let v = view.clone();
        add.connect_clicked(move |_| {
            v.list.unselect_all();
            v.open(None);
            v.form.name.grab_focus();
        });
    }
    {
        let v = view.clone();
        add_group.connect_clicked(move |_| {
            v.list.unselect_all();
            v.open_group(None);
        });
        let button = add_group.downgrade();
        let run = move || {
            if let Some(b) = button.upgrade() {
                b.emit_clicked()
            }
        };
        palette::offer(&add_group, "system-users-symbolic", tr("New group"), tr("Contacts"), run);
    }
    {
        let v = view.clone();
        save.connect_clicked(move |_| v.save());
    }
    {
        let v = view.clone();
        view.form.delete.connect_clicked(move |_| {
            if let Some(id) = v.current.get() {
                // Apart: in the `match`, the store would still be locked when drawing the view again.
                let res = v.service.store().delete_contact(id);
                match res {
                    Ok(()) => {
                        v.open(None);
                        v.refresh();
                        v.toast(tr("Contact deleted"));
                    }
                    Err(e) => v.toast(&e.to_string()),
                }
            }
        });
    }
    {
        let v = view.clone();
        view.form.write.connect_clicked(move |_| {
            if let Some(first) = split_list(&v.form.emails.text()).first() {
                compose(vec![Address { name: None, email: first.clone() }]);
            }
        });
    }
    let sync = {
        let v = view.clone();
        crate::dav_sync::button(service, &view.toasts, move || v.refresh())
    };
    side_header.pack_start(&sync);
    let files = {
        let v = view.clone();
        pim_files::button(Kind::Contacts, service, &view.toasts, move || v.refresh_list())
    };
    side_header.pack_end(&files);
    shortcuts::on(&toasts, move |command| match command {
        Command::New => shortcuts::press(&add),
        Command::Refresh => shortcuts::press(&sync),
        _ => false,
    });
    {
        let v = view.clone();
        side.add_top_bar(&crate::conflicts::banner(service, move || v.refresh_list()));
    }
    view.refresh();
    view.open(None);
    {
        let v = view.clone();
        toasts.connect_map(move |_| v.refresh());
        let v = view.clone();
        crate::device_sync::on_change(&toasts, move || v.refresh());
    }
    toasts.upcast()
}
