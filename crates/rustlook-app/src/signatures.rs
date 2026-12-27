// SPDX-License-Identifier: GPL-3.0-or-later
//! Signatures in the interface: the list in the account dialog and the composer's button.

use crate::icons::{self, RowIcon};
use crate::piece_dialog;
use crate::rich_editor::{Editor, Piece, SignaturePlace};
use adw::prelude::*;
use rustlook_core::{Signature, check_signatures};
use rustlook_i18n::tr;
use rustlook_service::Service;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

fn piece(s: &Signature) -> Piece {
    Piece::new(&s.body, s.html.as_deref(), &s.images)
}

/// Editable list of the signatures of an account. They are saved with the account.
pub struct List {
    pub group: adw::PreferencesGroup,
    service: Arc<Service>,
    signatures: RefCell<Vec<Signature>>,
    rows: RefCell<Vec<gtk::Widget>>,
}

impl List {
    pub fn new(service: &Arc<Service>, signatures: Vec<Signature>) -> Rc<Self> {
        let add = gtk::Button::builder()
            .icon_name("list-add-symbolic")
            .tooltip_text(tr("Add signature"))
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        let group = adw::PreferencesGroup::builder()
            .title(tr("Signatures"))
            .description(tr(
                "The marked one is added to the messages you write from this account. When composing you can choose another one.",
            ))
            .header_suffix(&add)
            .build();
        let list = Rc::new(Self {
            group,
            service: service.clone(),
            signatures: RefCell::new(signatures),
            rows: RefCell::default(),
        });
        let weak = Rc::downgrade(&list);
        add.connect_clicked(move |b| {
            if let Some(l) = weak.upgrade() {
                l.edit(b, None);
            }
        });
        list.refresh();
        list
    }

    pub fn read(&self) -> Vec<Signature> {
        self.signatures.borrow().clone()
    }

    fn refresh(self: &Rc<Self>) {
        for row in self.rows.take() {
            self.group.remove(&row);
        }
        let mut rows: Vec<gtk::Widget> = Vec::new();
        let none = gtk::CheckButton::new();
        let choice = |check: &gtk::CheckButton, i: Option<usize>| {
            check.set_valign(gtk::Align::Center);
            let weak = Rc::downgrade(self);
            check.connect_toggled(move |c| {
                if let Some(l) = weak.upgrade().filter(|_| c.is_active()) {
                    for (n, s) in l.signatures.borrow_mut().iter_mut().enumerate() {
                        s.default = Some(n) == i;
                    }
                }
            });
        };
        let signatures = self.signatures.borrow().clone();
        for (i, s) in signatures.iter().enumerate() {
            let check = gtk::CheckButton::builder()
                .group(&none)
                .active(s.default)
                .tooltip_text(tr("Use by default"))
                .build();
            choice(&check, Some(i));
            let row = adw::ActionRow::builder()
                .use_markup(false)
                .title(&s.name)
                .subtitle(s.body.lines().next().unwrap_or_default())
                .subtitle_lines(1)
                .activatable(true)
                .build();
            row.add_prefix(&check);
            let remove = gtk::Button::builder()
                .icon_name("user-trash-symbolic")
                .tooltip_text(tr("Remove signature"))
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .build();
            let weak = Rc::downgrade(self);
            remove.connect_clicked(move |_| {
                if let Some(l) = weak.upgrade() {
                    l.signatures.borrow_mut().remove(i);
                    l.refresh();
                }
            });
            row.add_suffix(&remove);
            row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
            let weak = Rc::downgrade(self);
            row.connect_activated(move |r| {
                if let Some(l) = weak.upgrade() {
                    l.edit(r, Some(i));
                }
            });
            rows.push(row.upcast());
        }
        if signatures.is_empty() {
            let row = adw::ActionRow::builder()
                .title(tr("Add signature"))
                .activatable(true)
                .build()
                .with_icon("list-add-symbolic");
            let weak = Rc::downgrade(self);
            row.connect_activated(move |r| {
                if let Some(l) = weak.upgrade() {
                    l.edit(r, None);
                }
            });
            rows.push(row.upcast());
        } else {
            none.set_active(signatures.iter().all(|s| !s.default));
            choice(&none, None);
            let row = adw::ActionRow::builder()
                .title(tr("No signature by default"))
                .activatable_widget(&none)
                .build();
            row.add_prefix(&none);
            rows.push(row.upcast());
        }
        for row in &rows {
            self.group.add(row);
        }
        self.rows.replace(rows);
    }

    /// Opens signature number `at`, or a new one.
    fn edit(self: &Rc<Self>, parent: &impl IsA<gtk::Widget>, at: Option<usize>) {
        let old = at.and_then(|i| self.signatures.borrow().get(i).cloned());
        // The first one is meant to be used.
        let default = old.as_ref().map_or(self.signatures.borrow().is_empty(), |s| s.default);
        let old = old.unwrap_or_default();
        let title = if at.is_some() { tr("Edit signature") } else { tr("New signature") };
        let list = self.clone();
        piece_dialog::present(
            parent,
            &self.service,
            title,
            (&old.name, &piece(&old)),
            move |name, piece| {
                let (body, html, images) = piece.parts();
                let new = Signature { name, body, html, images, default };
                let mut all = list.signatures.borrow().clone();
                match at {
                    Some(i) => all[i] = new,
                    None => all.push(new),
                }
                let all = check_signatures(&all).map_err(|e| e.to_string())?;
                list.signatures.replace(all);
                list.refresh();
                Ok(())
            },
        );
    }
}

/// The signature of the message being written, and the button to change it.
pub struct Chooser {
    pub button: gtk::MenuButton,
    service: Arc<Service>,
    editor: Rc<Editor>,
    signatures: RefCell<Vec<Signature>>,
    current: Cell<Option<usize>>,
}

impl Chooser {
    /// `place` is where the default signature goes; `None` for messages already started, which
    /// have theirs or none.
    pub fn new(
        service: &Arc<Service>,
        editor: &Rc<Editor>,
        account_id: i64,
        place: Option<SignaturePlace>,
    ) -> Rc<Self> {
        let button = gtk::MenuButton::builder()
            .icon_name("user-info-symbolic")
            .tooltip_text(tr("Signature"))
            .build();
        let chooser = Rc::new(Self {
            button,
            service: service.clone(),
            editor: editor.clone(),
            signatures: RefCell::new(service.store().signatures(account_id).unwrap_or_default()),
            current: Cell::new(None),
        });
        match place {
            Some(place) => {
                if let Some(i) = chooser.default() {
                    chooser.set(Some(i), place);
                }
            }
            None => {
                let pieces: Vec<Piece> = chooser.signatures.borrow().iter().map(piece).collect();
                chooser.current.set(editor.find_signature(&pieces));
            }
        }
        let popover = gtk::Popover::builder().css_classes(["menu"]).build();
        chooser.button.set_popover(Some(&popover));
        let weak = Rc::downgrade(&chooser);
        popover.connect_show(move |p| {
            if let Some(c) = weak.upgrade() {
                p.set_child(Some(&c.menu(p)));
            }
        });
        chooser
    }

    fn default(&self) -> Option<usize> {
        self.signatures.borrow().iter().position(|s| s.default)
    }

    fn set(&self, i: Option<usize>, place: SignaturePlace) {
        let new = i.and_then(|i| self.signatures.borrow().get(i).map(piece));
        self.editor.set_signature(new.as_ref(), place);
        self.current.set(i);
    }

    /// The message goes out from another account: its default signature replaces the current
    /// one, unless the user had removed it.
    pub fn change_account(&self, account_id: i64) {
        let removed = self.current.get().is_none() && self.default().is_some();
        let new = self.service.store().signatures(account_id).unwrap_or_default();
        self.signatures.replace(new);
        if removed {
            return;
        }
        let i = self.default();
        if i.is_some() || self.current.get().is_some() {
            self.set(i, SignaturePlace::AboveQuote);
        }
    }

    fn menu(self: &Rc<Self>, popover: &gtk::Popover) -> gtk::Box {
        let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let signatures = self.signatures.borrow();
        if signatures.is_empty() {
            list.append(
                &gtk::Label::builder()
                    .label(tr("Create your signatures in Accounts → Edit"))
                    .css_classes(["dim-label"])
                    .margin_top(6)
                    .margin_bottom(6)
                    .margin_start(6)
                    .margin_end(6)
                    .build(),
            );
            return list;
        }
        let names = signatures.iter().map(|s| s.name.as_str()).enumerate();
        let items = names.map(|(i, n)| (Some(i), n)).chain([(None, tr("No signature"))]);
        for (i, name) in items {
            let child = icons::content("object-select-symbolic", name);
            if let Some(mark) = child.first_child().filter(|_| i != self.current.get()) {
                mark.set_opacity(0.0);
            }
            let weak = Rc::downgrade(self);
            list.append(&icons::menu_item(popover, &child, move |_| {
                if let Some(c) = weak.upgrade() {
                    c.set(i, SignaturePlace::AboveQuote);
                }
            }));
        }
        list
    }
}
