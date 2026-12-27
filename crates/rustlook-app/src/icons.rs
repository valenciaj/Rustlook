// SPDX-License-Identifier: GPL-3.0-or-later
//! Icons for settings rows and menus.
//!
//! Names must exist in Adwaita, the only icon theme shipped with the macOS and Windows builds.

use adw::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

/// Puts an icon at the start of a settings row.
pub trait RowIcon: Sized {
    fn with_icon(self, icon: &str) -> Self;
}

macro_rules! row_icon {
    ($($row:ty),+) => {$(
        impl RowIcon for $row {
            fn with_icon(self, icon: &str) -> Self {
                self.add_prefix(&gtk::Image::from_icon_name(icon));
                self
            }
        }
    )+};
}
row_icon!(
    adw::ActionRow,
    adw::ComboRow,
    adw::EntryRow,
    adw::ExpanderRow,
    adw::PasswordEntryRow,
    adw::SpinRow,
    adw::SwitchRow
);

/// Icon and text, for a button's child.
pub fn content(icon: &str, label: &str) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    b.append(&gtk::Image::from_icon_name(icon));
    b.append(&gtk::Label::builder().label(label).xalign(0.0).hexpand(true).build());
    b
}

/// Item of a menu made with [`menu`], for the command palette.
pub struct Entry {
    pub icon: String,
    pub label: String,
    pub action: &'static str,
    button: gtk::glib::WeakRef<gtk::Button>,
}

impl Entry {
    pub fn activate(&self) -> bool {
        self.button.upgrade().is_some_and(|b| b.activate_action(self.action, None).is_ok())
    }
}

type Menu = (gtk::glib::WeakRef<gtk::Popover>, Vec<Rc<Entry>>);

thread_local! {
    static MENUS: RefCell<Vec<Menu>> = RefCell::default();
}

/// Items of the menus whose button is on screen and can be pressed.
pub fn entries() -> Vec<Rc<Entry>> {
    MENUS.with_borrow_mut(|menus| {
        menus.retain(|(p, _)| p.upgrade().is_some());
        menus
            .iter()
            .filter(|(p, _)| {
                let button = p.upgrade().and_then(|p| p.parent());
                button
                    .is_some_and(|b| b.is::<gtk::MenuButton>() && b.is_mapped() && b.is_sensitive())
            })
            .flat_map(|(_, e)| e.iter().cloned())
            .collect()
    })
}

/// Readable shortcut of an application action ("Ctrl+,"), if it has one.
fn shortcut(action: &str) -> Option<String> {
    if let Some(label) = crate::shortcuts::action_label(action) {
        return Some(label);
    }
    let app = gtk::gio::Application::default().and_downcast::<gtk::Application>()?;
    let accel = app.accels_for_action(action).into_iter().next()?;
    let (key, mods) = gtk::accelerator_parse(accel)?;
    Some(gtk::accelerator_get_label(key, mods).into())
}

/// Menu of `(icon, text, action)` items.
///
/// GTK 4 does not draw the icons of a `gio::Menu`, so this builds the same thing out of buttons
/// that carry the style of menu items. The command palette offers them too.
pub fn menu(items: &[(&str, &str, &'static str)]) -> gtk::Popover {
    let (popover, list) = empty_menu();
    let mut entries = Vec::new();
    for &(icon, label, action) in items {
        let child = content(icon, label);
        let accel = gtk::Label::builder().css_name("accelerator").build();
        child.append(&accel);
        // Read each time it opens, in case the shortcut has changed.
        popover.connect_show(move |_| {
            let text = shortcut(action);
            accel.set_visible(text.is_some());
            accel.set_label(&text.unwrap_or_default());
        });
        let item = menu_item(&popover, &child, move |b| {
            if let Err(e) = b.activate_action(action, None) {
                tracing::error!(action, error = %e, "menu action not found");
            }
        });
        list.append(&item);
        entries.push(Rc::new(Entry {
            icon: icon.into(),
            label: label.into(),
            action,
            button: item.downgrade(),
        }));
    }
    MENUS.with_borrow_mut(|m| m.push((popover.downgrade(), entries)));
    popover
}

/// Menu without items, and the box to add them to with [`menu_item`].
pub fn empty_menu() -> (gtk::Popover, gtk::Box) {
    let list = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .margin_top(6)
        .margin_bottom(6)
        .margin_start(6)
        .margin_end(6)
        .build();
    let popover = gtk::Popover::builder().child(&list).css_classes(["menu"]).build();
    // Arrow keys move between items, as in any menu.
    let keys = gtk::EventControllerKey::new();
    let items = list.clone();
    keys.connect_key_pressed(move |_, key, _, _| {
        let direction = match key {
            gtk::gdk::Key::Down | gtk::gdk::Key::KP_Down => gtk::DirectionType::TabForward,
            gtk::gdk::Key::Up | gtk::gdk::Key::KP_Up => gtk::DirectionType::TabBackward,
            _ => return gtk::glib::Propagation::Proceed,
        };
        if !items.child_focus(direction) {
            // Past the end: start again from the other side.
            items.child_focus(direction);
        }
        // The style highlights the "selected" item, not the focused one.
        if let Some(item) = items.focus_child() {
            item.set_state_flags(gtk::StateFlags::SELECTED, false);
        }
        gtk::glib::Propagation::Stop
    });
    popover.add_controller(keys);
    (popover, list)
}

/// Item of a menu made with [`empty_menu`]: closes it and then calls `f`.
pub fn menu_item(
    popover: &gtk::Popover,
    child: &impl IsA<gtk::Widget>,
    f: impl Fn(&gtk::Button) + 'static,
) -> gtk::Button {
    let item = gtk::Button::builder()
        .css_name("modelbutton")
        .accessible_role(gtk::AccessibleRole::MenuItem)
        .child(child)
        .build();
    let p = popover.downgrade();
    item.connect_clicked(move |b| {
        if let Some(p) = p.upgrade() {
            p.popdown();
        }
        f(b);
    });
    item.connect_has_focus_notify(|b| {
        if !b.has_focus() {
            b.unset_state_flags(gtk::StateFlags::SELECTED);
        }
    });
    item
}
