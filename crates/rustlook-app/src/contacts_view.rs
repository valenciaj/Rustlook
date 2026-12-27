// SPDX-License-Identifier: GPL-3.0-or-later
//! Contacts view: searchable list of groups and contacts on the left and editable card on the
//! right.

use crate::contact_groups::{self, GroupCard};
use crate::shortcuts::{self, Command};
use adw::prelude::*;
use rustlook_core::{Address, Contact, ContactGroup, NewContact};
use rustlook_i18n::tr;
use rustlook_service::Service;
use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

const LIST_LIMIT: usize = 500;

struct ContactsView {
    service: Arc<Service>,
    list: gtk::ListBox,
    search: gtk::SearchEntry,
    /// The groups come first in the list, then the contacts.
    groups: RefCell<Vec<ContactGroup>>,
    shown: RefCell<Vec<Contact>>,
    /// Contact open in the card (`None` = new).
    current: Cell<Option<i64>>,
    form: Form,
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
    notes: gtk::TextBuffer,
    delete: gtk::Button,
    write: gtk::Button,
}

fn split_list(s: &str) -> Vec<String> {
    s.split([',', ';']).map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()
}

impl ContactsView {
    fn refresh_list(self: &Rc<Self>) {
        let q = self.search.text().to_string();
        let contacts = self.service.store().search_contacts(&q, LIST_LIMIT).unwrap_or_default();
        let typed = q.trim().to_lowercase();
        let mut groups = self.service.store().contact_groups().unwrap_or_default();
        groups.retain(|g| g.group.name.to_lowercase().contains(&typed));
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
        for c in &contacts {
            let k = &c.contact;
            let title =
                if k.full_name.is_empty() { k.emails[0].clone() } else { k.full_name.clone() };
            let row = adw::ActionRow::builder()
                .title(gtk::glib::markup_escape_text(&title).as_str())
                .subtitle(gtk::glib::markup_escape_text(&k.emails.join(", ")).as_str())
                .build();
            row.add_prefix(&adw::Avatar::new(32, Some(&title), true));
            self.list.append(&row);
        }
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

    fn open(&self, c: Option<&Contact>) {
        let f = &self.form;
        self.current.set(c.map(|c| c.id));
        let k = c.map(|c| c.contact.clone()).unwrap_or_default();
        f.title.set_title(if c.is_some() { tr("Contact") } else { tr("New contact") });
        f.name.set_text(&k.full_name);
        f.org.set_text(&k.organization);
        f.emails.set_text(&k.emails.join(", "));
        f.phones.set_text(&k.phones.join(", "));
        f.notes.set_text(&k.notes);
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
        };
        let res = match self.current.get() {
            Some(id) => self.service.store().update_contact(id, &new),
            None => self.service.store().add_contact(&new),
        };
        match res {
            Ok(c) => {
                self.current.set(Some(c.id));
                f.delete.set_visible(true);
                f.write.set_sensitive(!c.contact.emails.is_empty());
                f.title.set_title(tr("Contact"));
                self.refresh_list();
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
    side_box.append(&search);
    side_box.append(&gtk::ScrolledWindow::builder().child(&list).vexpand(true).build());
    let side = adw::ToolbarView::new();
    side.add_top_bar(&side_header);
    side.set_content(Some(&side_box));
    let side_page = adw::NavigationPage::builder().title(tr("Contacts")).child(&side).build();

    // Card.
    let form = Form {
        title: adw::WindowTitle::new(tr("Contact"), ""),
        name: adw::EntryRow::builder().title(tr("Name")).build(),
        org: adw::EntryRow::builder().title(tr("Organisation")).build(),
        emails: adw::EntryRow::builder().title(tr("Emails (comma-separated)")).build(),
        phones: adw::EntryRow::builder().title(tr("Phones (comma-separated)")).build(),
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
    };
    let page = adw::PreferencesPage::new();
    let group = adw::PreferencesGroup::new();
    for r in [&form.name, &form.org, &form.emails, &form.phones] {
        group.add(r);
    }
    page.add(&group);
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
        groups: RefCell::default(),
        shown: RefCell::default(),
        current: Cell::new(None),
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
    }
    {
        let v = view.clone();
        save.connect_clicked(move |_| v.save());
    }
    {
        let v = view.clone();
        view.form.delete.connect_clicked(move |_| {
            if let Some(id) = v.current.get() {
                match v.service.store().delete_contact(id) {
                    Ok(()) => {
                        v.open(None);
                        v.refresh_list();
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
        crate::dav_sync::button(service, &view.toasts, move || v.refresh_list())
    };
    side_header.pack_start(&sync);
    shortcuts::on(&toasts, move |command| match command {
        Command::New => shortcuts::press(&add),
        Command::Refresh => shortcuts::press(&sync),
        _ => false,
    });
    view.refresh_list();
    view.open(None);
    {
        let v = view.clone();
        toasts.connect_map(move |_| v.refresh_list());
    }
    toasts.upcast()
}
