// SPDX-License-Identifier: GPL-3.0-or-later
//! Row of buttons that fits any width: those without room go to a "More actions" menu. Without
//! it, the buttons of a pane would decide how narrow the pane can be.

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib;
use rustlook_i18n::tr;
use std::cell::{Cell, RefCell};

const SPACING: i32 = 2;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct OverflowBar {
        pub items: RefCell<Vec<gtk::Widget>>,
        pub more: gtk::MenuButton,
        /// Inside the menu, the buttons that did not fit when it was opened.
        pub list: gtk::Box,
        /// How many fit in the current width.
        pub shown: Cell<usize>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for OverflowBar {
        const NAME: &'static str = "RustlookOverflowBar";
        type Type = super::OverflowBar;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for OverflowBar {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            self.more.set_icon_name("view-more-symbolic");
            self.more.set_tooltip_text(Some(tr("More actions")));
            self.more.set_parent(&*obj);
            self.list.set_spacing(SPACING);
            self.list.add_css_class("toolbar");
            let popover = gtk::Popover::builder().child(&self.list).build();
            self.more.set_popover(Some(&popover));
            let weak = obj.downgrade();
            // Before it opens: filled while it appears, it closed again
            // from the second time on.
            self.more.set_create_popup_func(move |_| {
                if let Some(bar) = weak.upgrade() {
                    bar.imp().fill_menu();
                }
            });
            let weak = obj.downgrade();
            popover.connect_closed(move |_| {
                let weak = weak.clone();
                // Afterwards: the button that closed it is still handling its click.
                glib::idle_add_local_once(move || {
                    if let Some(bar) = weak.upgrade() {
                        bar.imp().empty_menu();
                    }
                });
            });
        }

        fn dispose(&self) {
            for w in self.items.take() {
                if w.parent().as_ref() == Some(self.obj().upcast_ref()) {
                    w.unparent();
                }
            }
            self.more.unparent();
        }
    }

    impl WidgetImpl for OverflowBar {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            let more = self.more.measure(orientation, -1);
            if orientation == gtk::Orientation::Horizontal {
                return (more.0, self.widths().iter().sum::<i32>().max(more.0), -1, -1);
            }
            let items = self.items.borrow();
            let heights = items.iter().map(|w| w.measure(orientation, -1)).chain([more]);
            let (min, nat) = heights.fold((0, 0), |a, h| (a.0.max(h.0), a.1.max(h.1)));
            (min, nat, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            let more = self.more.measure(gtk::Orientation::Horizontal, -1).1;
            // What is in the menu stays there until it is closed.
            if self.list.first_child().is_none() {
                self.shown.set(fitting(&self.widths(), more, width));
            }
            let rtl = self.obj().direction() == gtk::TextDirection::Rtl;
            let mut x = 0;
            let mut place = |w: &gtk::Widget, size: i32| {
                let left = if rtl { width - x - size } else { x };
                w.size_allocate(&gtk::Allocation::new(left, 0, size, height), baseline);
                x += size + SPACING;
            };
            let items = self.items.borrow();
            let shown = self.shown.get();
            for (i, w) in items.iter().enumerate() {
                if w.parent().as_ref() != Some(self.obj().upcast_ref()) {
                    continue;
                }
                w.set_child_visible(i < shown);
                if i < shown && w.is_visible() {
                    place(w, w.measure(gtk::Orientation::Horizontal, -1).1);
                }
            }
            let some_left = shown < items.len();
            self.more.set_child_visible(some_left);
            if some_left {
                place(self.more.upcast_ref(), more);
            }
        }
    }

    impl OverflowBar {
        /// Width of each button with the space before it; 0 if it is hidden.
        fn widths(&self) -> Vec<i32> {
            let mut first = true;
            let width = |w: &gtk::Widget| {
                if !w.get_visible() {
                    return 0;
                }
                let space = if std::mem::take(&mut first) { 0 } else { SPACING };
                w.measure(gtk::Orientation::Horizontal, -1).1 + space
            };
            self.items.borrow().iter().map(width).collect()
        }

        fn fill_menu(&self) {
            for w in self.items.borrow().iter().skip(self.shown.get()) {
                if w.parent().as_ref() == Some(self.obj().upcast_ref()) {
                    w.unparent();
                    w.set_child_visible(true);
                    self.list.append(w);
                }
            }
        }

        fn empty_menu(&self) {
            if self.more.is_active() {
                return;
            }
            for w in self.items.borrow().iter() {
                if w.parent().as_ref() == Some(self.list.upcast_ref()) {
                    self.list.remove(w);
                    w.insert_before(&*self.obj(), Some(&self.more));
                }
            }
        }
    }
}

/// How many of these widths fit, leaving room for the menu button unless all of them do.
fn fitting(widths: &[i32], more: i32, available: i32) -> usize {
    if widths.iter().sum::<i32>() <= available {
        return widths.len();
    }
    let mut left = available - more - SPACING;
    let fits = |w: &&i32| {
        left -= **w;
        left >= 0
    };
    widths.iter().take_while(fits).count()
}

glib::wrapper! {
    pub struct OverflowBar(ObjectSubclass<imp::OverflowBar>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for OverflowBar {
    fn default() -> Self {
        glib::Object::new()
    }
}

impl OverflowBar {
    /// Adds a button at the end: the last ones are the first to go to the menu.
    pub fn append(&self, w: &impl IsA<gtk::Widget>) {
        let imp = self.imp();
        w.insert_before(self, Some(&imp.more));
        let close = {
            let more = imp.more.downgrade();
            move || {
                if let Some(more) = more.upgrade() {
                    more.popdown();
                }
            }
        };
        if let Some(b) = w.dynamic_cast_ref::<gtk::Button>() {
            b.connect_clicked(move |_| close());
        } else if let Some(b) = w.dynamic_cast_ref::<gtk::MenuButton>() {
            // Its own menu opens over this one, and both close together: this one afterwards,
            // when GTK has finished closing the other.
            b.connect_active_notify(move |b| {
                if !b.is_active() {
                    glib::idle_add_local_once(close.clone());
                }
            });
        }
        imp.items.borrow_mut().push(w.clone().upcast());
    }

    /// Opens the menu of one of the buttons, also if it is among those without room.
    pub fn popup(button: &gtk::MenuButton) {
        let bar = button.parent().and_downcast::<Self>();
        match bar {
            Some(bar) if !button.is_child_visible() && bar.is_mapped() => {
                bar.imp().more.popup();
                let button = button.clone();
                glib::idle_add_local_once(move || button.popup());
            }
            _ => button.popup(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_does_not_fit_goes_to_the_menu() {
        let widths = [34, 36, 36, 36];
        assert_eq!(fitting(&widths, 34, 142), 4);
        // Three would fit, but not with the menu button.
        assert_eq!(fitting(&widths, 34, 141), 2);
        assert_eq!(fitting(&widths, 34, 70), 1);
        assert_eq!(fitting(&widths, 34, 34), 0);
    }
}
