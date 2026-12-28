// SPDX-License-Identifier: GPL-3.0-or-later
//! Dividers between folders, list and message: dragged with the mouse (or with F8 and the
//! arrows), and remembered for the next time.

use gtk::glib;
use gtk::prelude::*;
use rustlook_core::config::ViewConfig;
use rustlook_service::Service;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

/// Wait after the last movement before saving, so as not to write the file at every try.
const SAVE_DELAY: Duration = Duration::from_millis(300);

/// What a divider changes: the size of the pane before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Size {
    FoldersWidth,
    ListWidth,
    /// In percent, so that it suits any window height.
    ListHeight,
}

impl Size {
    fn orientation(self) -> gtk::Orientation {
        match self {
            Size::FoldersWidth | Size::ListWidth => gtk::Orientation::Horizontal,
            Size::ListHeight => gtk::Orientation::Vertical,
        }
    }

    fn setting(self, c: &mut ViewConfig) -> &mut u32 {
        match self {
            Size::FoldersWidth => &mut c.folders_width,
            Size::ListWidth => &mut c.list_width,
            Size::ListHeight => &mut c.list_height,
        }
    }

    /// Place of the divider for a setting (0: automatic) in `total` pixels.
    fn position(self, setting: u32, total: i32) -> i32 {
        let percent = |n: u32| (i64::from(total) * i64::from(n) / 100) as i32;
        match (self, setting) {
            (Size::FoldersWidth, 0) => percent(25).min(280),
            (Size::ListWidth, 0) => percent(40).min(480),
            (Size::ListHeight, 0) => percent(40),
            (Size::ListHeight, n) => percent(n),
            (_, n) => i32::try_from(n).unwrap_or(i32::MAX),
        }
    }

    /// Setting for a divider that was left at `position`.
    fn setting_at(self, position: i32, total: i32) -> u32 {
        let (position, total) = (i64::from(position.max(1)), i64::from(total.max(1)));
        let n = match self {
            Size::ListHeight => (position * 100 + total / 2) / total,
            _ => position,
        };
        n.max(1) as u32
    }
}

/// Two panes with a divider that can be moved.
pub(super) struct Divider {
    paned: gtk::Paned,
    size: Size,
    service: Arc<Service>,
    setting: Cell<u32>,
    /// The mouse is moving the divider. GTK also moves it when the window changes, and that is
    /// not to be remembered.
    dragging: Cell<bool>,
    moved: Cell<bool>,
    save: RefCell<Option<glib::SourceId>>,
}

impl Divider {
    pub(super) fn new(
        service: &Arc<Service>,
        size: Size,
        start: &impl IsA<gtk::Widget>,
        end: &impl IsA<gtk::Widget>,
    ) -> Rc<Self> {
        let paned = gtk::Paned::builder()
            .orientation(size.orientation())
            .start_child(start)
            .end_child(end)
            .resize_start_child(false)
            .shrink_start_child(false)
            .shrink_end_child(false)
            .wide_handle(size == Size::ListHeight)
            .build();
        let d = Rc::new(Self {
            paned,
            size,
            service: service.clone(),
            setting: Cell::new(*size.setting(&mut service.settings().view)),
            dragging: Cell::new(false),
            moved: Cell::new(false),
            save: RefCell::default(),
        });
        let on = |name: &str, f: fn(&Rc<Self>)| {
            let weak = Rc::downgrade(&d);
            d.paned.connect_notify_local(Some(name), move |_, _| {
                if let Some(d) = weak.upgrade() {
                    f(&d);
                }
            });
        };
        on("min-position", |d| d.place());
        on("max-position", |d| d.place());
        on("position", |d| d.moved.set(d.dragging.get()));
        // The gestures with which `gtk::Paned` moves the divider: one for touch and one for mouse.
        let controllers = d.paned.observe_controllers();
        for gesture in controllers.iter::<glib::Object>().flatten() {
            let Ok(gesture) = gesture.downcast::<gtk::GestureDrag>() else { continue };
            let weak = Rc::downgrade(&d);
            // Claimed only if the press was on this divider, not on what is inside the panes.
            gesture.connect_sequence_state_changed(move |_, _, state| {
                if let Some(d) = weak.upgrade() {
                    d.dragging.set(state == gtk::EventSequenceState::Claimed);
                    d.moved.set(false);
                }
            });
            let weak = Rc::downgrade(&d);
            gesture.connect_end(move |_, _| {
                if let Some(d) = weak.upgrade() {
                    d.dragging.set(false);
                    if d.moved.take() {
                        d.keep();
                    }
                }
            });
        }
        // With the keyboard (F8, arrows and Enter).
        let weak = Rc::downgrade(&d);
        d.paned.connect_accept_position(move |_| {
            if let Some(d) = weak.upgrade() {
                d.keep();
            }
            false
        });
        d
    }

    pub(super) fn widget(&self) -> &gtk::Paned {
        &self.paned
    }

    /// Takes the size from the settings again.
    pub(super) fn reload(&self) {
        if self.save.borrow().is_none() {
            self.setting.set(*self.size.setting(&mut self.service.settings().view));
            self.place();
        }
    }

    fn total(&self) -> i32 {
        self.paned.size(self.size.orientation())
    }

    /// Puts the divider in its place, or as near as the window allows.
    fn place(&self) {
        let (min, max) = (self.paned.min_position(), self.paned.max_position());
        if self.dragging.get() || max <= 0 || max == i32::MAX {
            return;
        }
        let position = self.size.position(self.setting.get(), self.total()).min(max).max(min);
        if position != self.paned.position() {
            self.paned.set_position(position);
        }
    }

    /// Keeps the place where the person has left the divider.
    fn keep(self: &Rc<Self>) {
        self.setting.set(self.size.setting_at(self.paned.position(), self.total()));
        if let Some(earlier) = self.save.take() {
            earlier.remove();
        }
        let d = self.clone();
        let save = glib::timeout_add_local_once(SAVE_DELAY, move || {
            d.save.take();
            d.remember();
        });
        self.save.replace(Some(save));
    }

    fn remember(&self) {
        let saved = self.service.change_settings(|c| {
            let mut c = c.clone();
            *self.size.setting(&mut c.view) = self.setting.get();
            Ok(c)
        });
        if let Err(e) = saved {
            tracing::warn!("could not remember the size of the panes: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_sizes_have_a_maximum() {
        assert_eq!(Size::FoldersWidth.position(0, 1000), 250);
        assert_eq!(Size::FoldersWidth.position(0, 3000), 280);
        assert_eq!(Size::ListWidth.position(0, 900), 360);
        assert_eq!(Size::ListWidth.position(0, 3000), 480);
        assert_eq!(Size::ListHeight.position(0, 800), 320);
    }

    #[test]
    fn widths_are_pixels_and_heights_a_percentage() {
        assert_eq!(Size::ListWidth.setting_at(612, 900), 612);
        assert_eq!(Size::ListWidth.position(612, 2000), 612);
        assert_eq!(Size::ListHeight.setting_at(400, 800), 50);
        assert_eq!(Size::ListHeight.position(50, 1200), 600);
        // 0 would mean automatic.
        assert_eq!(Size::ListHeight.setting_at(0, 800), 1);
    }
}
