// SPDX-License-Identifier: GPL-3.0-or-later
//! After the first key of a shortcut of two (G), a card at the bottom with the ones that can
//! follow it.

use crate::shortcuts;
use adw::prelude::*;

/// Puts the card over `content`.
pub fn over(content: &impl IsA<gtk::Widget>) -> gtk::Widget {
    let grid = gtk::Grid::builder()
        .row_spacing(6)
        .column_spacing(12)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(18)
        .margin_end(18)
        .build();
    let card = gtk::Frame::builder()
        .css_classes(["background"])
        .child(&grid)
        .margin_bottom(24)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::End)
        .can_target(false)
        .visible(false)
        .build();
    let overlay = gtk::Overlay::builder().child(content).build();
    overlay.add_overlay(&card);
    let (card, grid) = (card.downgrade(), grid.downgrade());
    shortcuts::on_pending(move |options| {
        let (Some(card), Some(grid)) = (card.upgrade(), grid.upgrade()) else { return };
        card.set_visible(!options.is_empty());
        while let Some(child) = grid.first_child() {
            grid.remove(&child);
        }
        for (n, (key, title)) in options.iter().enumerate() {
            // In two columns, each with the key and the command.
            let (column, row) = (n as i32 % 2 * 2, n as i32 / 2);
            grid.attach(&gtk::ShortcutLabel::new(key), column, row, 1, 1);
            grid.attach(
                &gtk::Label::builder().label(title).xalign(0.0).build(),
                column + 1,
                row,
                1,
                1,
            );
        }
    });
    overlay.upcast()
}
