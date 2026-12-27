// SPDX-License-Identifier: GPL-3.0-or-later
//! Small dialogs shared by the views: ask for a name, and confirm.

use crate::icons::RowIcon;
use adw::prelude::*;
use rustlook_i18n::tr;

/// Row to type a name.
pub fn name_row(text: &str) -> adw::EntryRow {
    adw::EntryRow::builder()
        .title(tr("Name"))
        .text(text)
        .activates_default(true)
        .build()
        .with_icon("document-edit-symbolic")
}

/// Dialog with some rows; it can only be accepted with a name.
pub fn ask(
    parent: &impl IsA<gtk::Widget>,
    heading: &str,
    accept: &str,
    name: &adw::EntryRow,
    rows: &[&gtk::Widget],
    run: impl Fn() + 'static,
) {
    let list = gtk::ListBox::builder()
        .css_classes(["boxed-list"])
        .selection_mode(gtk::SelectionMode::None)
        .build();
    for r in rows {
        list.append(*r);
    }
    let alert = adw::AlertDialog::builder().heading(heading).extra_child(&list).build();
    alert.add_responses(&[("cancel", tr("Cancel")), ("ok", accept)]);
    alert.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    alert.set_default_response(Some("ok"));
    alert.set_close_response("cancel");
    let valid = |n: &adw::EntryRow| !n.text().trim().is_empty();
    alert.set_response_enabled("ok", valid(name));
    let weak = alert.downgrade();
    name.connect_changed(move |n| {
        if let Some(a) = weak.upgrade() {
            a.set_response_enabled("ok", valid(n));
        }
    });
    alert.connect_response(Some("ok"), move |_, _| run());
    alert.present(Some(parent));
    name.grab_focus();
}

/// Question before something that cannot be undone.
pub fn confirm(
    parent: &impl IsA<gtk::Widget>,
    heading: &str,
    body: &str,
    accept: &str,
    run: impl Fn() + 'static,
) {
    let alert = adw::AlertDialog::new(Some(heading), Some(body));
    alert.add_responses(&[("cancel", tr("Cancel")), ("ok", accept)]);
    alert.set_response_appearance("ok", adw::ResponseAppearance::Destructive);
    alert.set_default_response(Some("cancel"));
    alert.set_close_response("cancel");
    alert.connect_response(Some("ok"), move |_, _| run());
    alert.present(Some(parent));
}
