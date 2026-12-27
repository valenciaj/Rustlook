// SPDX-License-Identifier: GPL-3.0-or-later
//! Card of a contact group: its name and who is in it.

use crate::icons::RowIcon;
use adw::prelude::*;
use rustlook_core::{Address, ContactGroup, GroupMember, NewContactGroup, parse_recipients};
use rustlook_i18n::{tr, trf};
use rustlook_service::Service;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

pub struct GroupCard {
    pub page: adw::NavigationPage,
    service: Arc<Service>,
    /// Group open in the card (`None` = new).
    current: Cell<Option<i64>>,
    members: RefCell<Vec<GroupMember>>,
    title: adw::WindowTitle,
    name: adw::EntryRow,
    add: adw::EntryRow,
    list: gtk::ListBox,
    delete: gtk::Button,
    write: gtk::Button,
    /// What to say when a group is saved (`true`) or deleted (`false`).
    changed: Box<dyn Fn(bool)>,
    toast: Box<dyn Fn(&str)>,
}

impl GroupCard {
    /// `compose` opens the composer with those recipients.
    pub fn new(
        service: &Arc<Service>,
        compose: Rc<dyn Fn(Vec<Address>)>,
        changed: impl Fn(bool) + 'static,
        toast: impl Fn(&str) + 'static,
    ) -> Rc<Self> {
        let title = adw::WindowTitle::new(tr("Group"), "");
        let name =
            adw::EntryRow::builder().title(tr("Name")).build().with_icon("system-users-symbolic");
        let add = adw::EntryRow::builder()
            .title(tr("Add contacts or addresses"))
            .build()
            .with_icon("contact-new-symbolic");
        crate::recipients::attach(&add, service);
        let add_button = gtk::Button::builder()
            .icon_name("list-add-symbolic")
            .tooltip_text(tr("Add to the group"))
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        add.add_suffix(&add_button);
        let list = gtk::ListBox::builder()
            .css_classes(["boxed-list"])
            .selection_mode(gtk::SelectionMode::None)
            .build();
        list.set_placeholder(Some(
            &gtk::Label::builder()
                .label(tr("Nobody in the group yet"))
                .css_classes(["dim-label"])
                .margin_top(12)
                .margin_bottom(12)
                .build(),
        ));
        let page = adw::PreferencesPage::new();
        let name_group = adw::PreferencesGroup::builder()
            .description(tr("Type the group's name as a recipient to write to everyone in it. To hide the addresses from each other, put it in Bcc."))
            .build();
        name_group.add(&name);
        page.add(&name_group);
        let add_group = adw::PreferencesGroup::builder().title(tr("Members")).build();
        add_group.add(&add);
        page.add(&add_group);
        let list_group = adw::PreferencesGroup::new();
        list_group.add(&list);
        page.add(&list_group);

        let save =
            gtk::Button::builder().label(tr("Save")).css_classes(["suggested-action"]).build();
        let delete = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text(tr("Delete group"))
            .css_classes(["destructive-action"])
            .build();
        let write = gtk::Button::builder()
            .icon_name("mail-message-new-symbolic")
            .tooltip_text(tr("Write to the group"))
            .build();
        let header = adw::HeaderBar::builder().title_widget(&title).build();
        header.pack_end(&save);
        header.pack_end(&write);
        header.pack_start(&delete);
        let view = adw::ToolbarView::new();
        view.add_top_bar(&header);
        view.set_content(Some(&page));

        let card = Rc::new(Self {
            page: adw::NavigationPage::builder().title(tr("Group")).child(&view).build(),
            service: service.clone(),
            current: Cell::new(None),
            members: RefCell::default(),
            title,
            name,
            add,
            list,
            delete,
            write,
            changed: Box::new(changed),
            toast: Box::new(toast),
        });
        // Weak: the card owns these widgets.
        let on = |f: fn(&Rc<Self>)| {
            let card = Rc::downgrade(&card);
            move || {
                if let Some(card) = card.upgrade() {
                    f(&card)
                }
            }
        };
        let add_typed = on(|c| {
            c.add_typed();
        });
        card.add.connect_entry_activated({
            let add_typed = add_typed.clone();
            move |_| add_typed()
        });
        add_button.connect_clicked(move |_| add_typed());
        let f = on(Self::save);
        save.connect_clicked(move |_| f());
        let f = on(Self::delete);
        card.delete.connect_clicked(move |_| f());
        let weak = Rc::downgrade(&card);
        card.write.connect_clicked(move |_| {
            if let Some(c) = weak.upgrade() {
                compose(c.members.borrow().iter().map(GroupMember::address).collect());
            }
        });
        card
    }

    pub fn open(self: &Rc<Self>, g: Option<&ContactGroup>) {
        self.current.set(g.map(|g| g.id));
        let group = g.map(|g| g.group.clone()).unwrap_or_default();
        self.title.set_title(if g.is_some() { tr("Group") } else { tr("New group") });
        self.name.set_text(&group.name);
        self.add.set_text("");
        self.delete.set_visible(g.is_some());
        *self.members.borrow_mut() = group.members;
        self.refresh();
        if g.is_none() {
            self.name.grab_focus();
        }
    }

    fn refresh(self: &Rc<Self>) {
        self.list.remove_all();
        let members = self.members.borrow();
        self.write.set_sensitive(!members.is_empty());
        for m in members.iter() {
            let title = m.name.as_deref().unwrap_or(&m.email);
            let row = adw::ActionRow::builder().title(gtk::glib::markup_escape_text(title)).build();
            if m.name.is_some() {
                row.set_subtitle(&gtk::glib::markup_escape_text(&m.email));
            }
            row.add_prefix(&adw::Avatar::new(32, Some(title), true));
            let remove = gtk::Button::builder()
                .icon_name("window-close-symbolic")
                .tooltip_text(tr("Remove from the group"))
                .valign(gtk::Align::Center)
                .css_classes(["flat", "circular"])
                .build();
            let (card, email) = (Rc::downgrade(self), m.email.clone());
            remove.connect_clicked(move |_| {
                let Some(card) = card.upgrade() else { return };
                card.members.borrow_mut().retain(|m| m.email != email);
                card.refresh();
            });
            row.add_suffix(&remove);
            self.list.append(&row);
        }
    }

    /// Moves what is typed to the list. `false` if there is something wrong with it.
    fn add_typed(self: &Rc<Self>) -> bool {
        let found = {
            let store = self.service.store();
            store.contact_groups().map_err(|e| e.to_string()).and_then(|groups| {
                parse_recipients(&self.add.text(), &groups)
                    .map_err(|e| e.to_string())?
                    .iter()
                    .map(|a| store.group_member(a).map_err(|e| e.to_string()))
                    .collect::<Result<Vec<_>, _>>()
            })
        };
        match found {
            Ok(found) => {
                let mut members = self.members.borrow_mut();
                for m in found {
                    if !members.iter().any(|o| o.email.eq_ignore_ascii_case(&m.email)) {
                        members.push(m);
                    }
                }
                drop(members);
                self.add.set_text("");
                self.refresh();
                true
            }
            Err(e) => {
                (self.toast)(&e);
                false
            }
        }
    }

    fn save(self: &Rc<Self>) {
        // Whatever was typed and not added yet counts too.
        if !self.add_typed() {
            return;
        }
        let new = NewContactGroup {
            name: self.name.text().to_string(),
            members: self.members.borrow().clone(),
        };
        let res = match self.current.get() {
            Some(id) => self.service.store().update_contact_group(id, &new),
            None => self.service.store().add_contact_group(&new),
        };
        match res {
            Ok(g) => {
                self.open(Some(&g));
                (self.changed)(true);
            }
            Err(e) => (self.toast)(&e.to_string()),
        }
    }

    fn delete(self: &Rc<Self>) {
        let Some(id) = self.current.get() else { return };
        let res = self.service.store().delete_contact_group(id);
        match res {
            Ok(()) => (self.changed)(false),
            Err(e) => (self.toast)(&e.to_string()),
        }
    }
}

/// How many people there are in the group, for lists.
pub fn count(g: &ContactGroup) -> String {
    match g.group.members.len() {
        1 => tr("1 member").to_string(),
        n => trf!("{n} members", n = n),
    }
}
