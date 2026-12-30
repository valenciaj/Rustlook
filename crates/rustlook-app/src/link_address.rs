// SPDX-License-Identifier: GPL-3.0-or-later
//! Address of the link under the pointer, in the bottom left corner of a page, like browsers do.
//! Its colour says whether to trust it.
//!
//! On Linux it is drawn over the page. On macOS and Windows the page covers what GTK draws, so it
//! goes in a popover, which has a window of its own.

use gtk::prelude::*;
use rustlook_core::links::{LinkRisk, shown_address};
use rustlook_i18n::trf;
use std::rc::Rc;

/// Style, for `appearance.rs`.
pub const CSS: &str = "\
    .link-address { background-color: @popover_bg_color; color: @popover_fg_color; \
      border: 1px solid alpha(currentColor, 0.2); padding: 2px 8px; font-size: 0.9em; }\n\
    .link-address.other-site { background-color: @warning_bg_color; color: @warning_fg_color; }\n\
    .link-address.dangerous { background-color: @error_bg_color; color: @error_fg_color; \
      font-weight: bold; }\n\
    popover.link-popover > contents { background: none; border: none; border-radius: 0; \
      box-shadow: none; margin: 0; padding: 0; min-width: 0; min-height: 0; }\n";

/// How much to distrust each link of a page.
pub type Judge = Rc<dyn Fn(&str) -> LinkRisk>;

/// For pages without a sender.
pub fn no_judge() -> Judge {
    Rc::new(|_| LinkRisk::None)
}

fn label() -> gtk::Label {
    gtk::Label::builder()
        .css_classes(["link-address"])
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .single_line_mode(true)
        .can_target(false)
        .build()
}

/// Writes the address of a link. Returns whether there is something to show.
fn fill(label: &gtk::Label, link: &str, judge: &Judge) -> bool {
    let Some(address) = shown_address(link) else { return false };
    let risk = judge(link);
    for (class, on) in
        [("other-site", risk == LinkRisk::OtherSite), ("dangerous", risk == LinkRisk::Dangerous)]
    {
        if on {
            label.add_css_class(class);
        } else {
            label.remove_css_class(class);
        }
    }
    // Not everyone can tell the colours apart.
    label.set_text(&match risk {
        LinkRisk::Dangerous => trf!("Dangerous site: {address}", address = address),
        LinkRisk::None | LinkRisk::OtherSite => address,
    });
    true
}

/// Would an address at the bottom cover the pointer, which is this far from there?
fn covers(label: &gtk::Label, from_bottom: f64) -> bool {
    from_bottom < f64::from(label.measure(gtk::Orientation::Vertical, -1).1) * 1.5
}

/// The page with the address of its links on top.
#[cfg(target_os = "linux")]
pub fn overlay(view: &webkit::WebView, judge: Judge) -> gtk::Widget {
    use std::cell::Cell;
    use webkit::prelude::*;

    let label = label();
    label.set_halign(gtk::Align::Start);
    label.set_visible(false);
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
        let shown = target.link_uri().is_some_and(|link| fill(&label, &link, &judge));
        // At the top if it would cover the link itself.
        let covered = shown && covers(&label, f64::from(view.height()) - pointer.get());
        label.set_valign(if covered { gtk::Align::Start } else { gtk::Align::End });
        label.set_visible(shown);
    });
    overlay.upcast()
}

/// Shows the address over a corner of `area`, or hides it. `from_bottom` is how far the pointer is
/// from the bottom.
#[cfg(not(target_os = "linux"))]
pub fn show_over(area: &gtk::Widget, link: Option<&str>, judge: &Judge, from_bottom: f64) {
    remove_from(area);
    let label = label();
    if !area.is_mapped() || !link.is_some_and(|l| fill(&label, l, judge)) {
        return;
    }
    // A popover may be wider than its window.
    let width = label.measure(gtk::Orientation::Horizontal, -1).1.min(area.width());
    label.set_width_request(width);
    label.set_max_width_chars(1);
    let popover = gtk::Popover::builder()
        .css_classes(["link-popover"])
        .child(&label)
        .autohide(false)
        .has_arrow(false)
        .can_target(false)
        .can_focus(false)
        .halign(gtk::Align::Start)
        .build();
    popover.set_parent(area);
    // At the top if it would cover the link itself.
    let (side, y) = if covers(&label, from_bottom) {
        (gtk::PositionType::Bottom, 0)
    } else {
        (gtk::PositionType::Top, area.height())
    };
    popover.set_position(side);
    popover.set_pointing_to(Some(&gtk::gdk::Rectangle::new(0, y, 1, 0)));
    popover.popup();
    eprintln!("DIAG popup y {y} width {width} mapped {}", popover.is_mapped());
    let p = popover.downgrade();
    gtk::glib::timeout_add_local_once(std::time::Duration::from_secs(1), move || {
        let Some(p) = p.upgrade() else { return eprintln!("DIAG popover gone") };
        let s = p.surface().and_downcast::<gtk::gdk::Popup>();
        eprintln!(
            "DIAG later mapped {} size {}x{} at {:?}",
            p.is_mapped(),
            p.width(),
            p.height(),
            s.map(|s| (s.position_x(), s.position_y(), s.is_mapped()))
        );
    });
}

/// Takes the address away. It has to be done before the area is destroyed.
#[cfg(not(target_os = "linux"))]
pub fn remove_from(area: &gtk::Widget) {
    let mut child = area.first_child();
    while let Some(c) = child {
        child = c.next_sibling();
        if c.has_css_class("link-popover") {
            c.unparent();
        }
    }
}
