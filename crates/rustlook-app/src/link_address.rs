// SPDX-License-Identifier: GPL-3.0-or-later
//! Address of the link under the pointer, in the bottom left corner of a page, like browsers do.
//!
//! On macOS and Windows the page covers what GTK draws, so `native_web.rs` does it there.

use gtk::prelude::*;
use std::cell::Cell;
use std::rc::Rc;
use webkit::prelude::*;

/// Style, for `appearance.rs`.
pub const CSS: &str = ".link-address { background-color: @popover_bg_color; \
    color: @popover_fg_color; border: 1px solid alpha(currentColor, 0.2); padding: 2px 8px; \
    font-size: 0.9em; }\n";

/// The page with its address label on top.
pub fn overlay(view: &webkit::WebView) -> gtk::Widget {
    let label = gtk::Label::builder()
        .css_classes(["link-address"])
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .single_line_mode(true)
        .halign(gtk::Align::Start)
        .can_target(false)
        .visible(false)
        .build();
    let overlay = gtk::Overlay::builder().child(view).vexpand(true).hexpand(true).build();
    overlay.add_overlay(&label);

    let pointer = Rc::new(Cell::new(0.0));
    let motion = gtk::EventControllerMotion::builder()
        .propagation_phase(gtk::PropagationPhase::Capture)
        .build();
    let y = pointer.clone();
    motion.connect_enter(move |_, _, new| y.set(new));
    let y = pointer.clone();
    motion.connect_motion(move |_, _, new| y.set(new));
    let l = label.clone();
    motion.connect_leave(move |_| l.set_visible(false));
    overlay.add_controller(motion);

    view.connect_mouse_target_changed(move |view, target, _| {
        let address = target.link_uri().and_then(|u| rustlook_core::links::shown_address(&u));
        if let Some(address) = &address {
            label.set_text(address);
            // At the top if it would cover the link itself.
            let height = label.measure(gtk::Orientation::Vertical, -1).1;
            let covered = pointer.get() > f64::from(view.height() - height * 3 / 2);
            label.set_valign(if covered { gtk::Align::Start } else { gtk::Align::End });
        }
        label.set_visible(address.is_some());
    });
    overlay.upcast()
}
