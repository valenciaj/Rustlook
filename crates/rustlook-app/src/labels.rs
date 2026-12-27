// SPDX-License-Identifier: GPL-3.0-or-later
//! Coloured labels and virtual folders: Preferences → Labels, editors and pieces used by the
//! mail view.

use crate::icons::RowIcon;
use adw::prelude::*;
use gtk::glib;
use rustlook_core::config::Config;
use rustlook_core::{Label, NewLabel, NewSavedSearch, SavedSearch, SearchCriteria};
use rustlook_i18n::{tr, trf};
use rustlook_service::Service;
use std::rc::Rc;
use std::sync::Arc;

/// Action that reloads the sidebar and the list of the mail view.
pub const REFRESH_ACTION: &str = "refresh-mail";

/// Asks the mail view to reload (labels or folders changed).
pub fn refresh_mail() {
    if let Some(app) = gtk::gio::Application::default() {
        app.activate_action(REFRESH_ACTION, None);
    }
}

/// Colour dot (text with Pango markup, no CSS).
pub fn dot(color: &str) -> gtk::Label {
    gtk::Label::builder().use_markup(true).label(dot_markup(color)).build()
}

pub fn dot_markup(color: &str) -> String {
    // The colour is already validated (#rrggbb), but it is escaped anyway.
    format!("<span foreground=\"{}\">●</span>", glib::markup_escape_text(color))
}

/// The labels `ids` as "● Name", on one line.
pub fn chips(all: &[Label], ids: &[i64], small: bool) -> Option<gtk::Label> {
    let parts: Vec<String> = all
        .iter()
        .filter(|l| ids.contains(&l.id))
        .map(|l| format!("{} {}", dot_markup(&l.color), glib::markup_escape_text(&l.name)))
        .collect();
    if parts.is_empty() {
        return None;
    }
    let label = gtk::Label::builder()
        .use_markup(true)
        .label(parts.join("   "))
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build();
    if small {
        label.add_css_class("caption");
    }
    Some(label)
}

fn rgba_to_hex(c: &gtk::gdk::RGBA) -> String {
    let b = |x: f32| (x.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", b(c.red()), b(c.green()), b(c.blue()))
}

fn error(parent: &impl IsA<gtk::Widget>, msg: &str) {
    let alert = adw::AlertDialog::builder().heading(tr("Labels")).body(msg).build();
    alert.add_response("ok", tr("OK"));
    alert.present(Some(parent));
}

fn editor_dialog(title: &str, page: &adw::PreferencesPage) -> (adw::Dialog, gtk::Button) {
    let save = gtk::Button::builder().label(tr("Save")).css_classes(["suggested-action"]).build();
    let header = adw::HeaderBar::new();
    header.pack_end(&save);
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(page));
    let dialog = adw::Dialog::builder().title(title).content_width(440).child(&view).build();
    (dialog, save)
}

/// Create (`existing = None`) or change a label.
pub fn label_editor(
    parent: &impl IsA<gtk::Widget>,
    service: &Arc<Service>,
    existing: Option<Label>,
    on_done: impl Fn() + 'static,
) {
    let page = adw::PreferencesPage::new();
    let group = adw::PreferencesGroup::new();
    page.add(&group);
    let name =
        adw::EntryRow::builder().title(tr("Name")).build().with_icon("text-x-generic-symbolic");
    let color_button = gtk::ColorDialogButton::builder()
        .dialog(&gtk::ColorDialog::builder().with_alpha(false).build())
        .valign(gtk::Align::Center)
        .build();
    let color_row =
        adw::ActionRow::builder().title(tr("Colour")).build().with_icon("color-select-symbolic");
    color_row.add_suffix(&color_button);
    group.add(&name);
    group.add(&color_row);
    // Quick palette.
    let palette = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .max_children_per_line(10)
        .margin_top(12)
        .build();
    for c in rustlook_core::PALETTE {
        let b = gtk::Button::builder().child(&dot(c)).css_classes(["flat", "circular"]).build();
        let (cb, c) = (color_button.clone(), c.to_string());
        b.connect_clicked(move |_| {
            if let Ok(rgba) = gtk::gdk::RGBA::parse(&c) {
                cb.set_rgba(&rgba);
            }
        });
        palette.insert(&b, -1);
    }
    group.add(&palette);
    let initial = existing.as_ref().map(|l| l.color.as_str()).unwrap_or(rustlook_core::PALETTE[5]);
    if let Ok(rgba) = gtk::gdk::RGBA::parse(initial) {
        color_button.set_rgba(&rgba);
    }
    if let Some(l) = &existing {
        name.set_text(&l.name);
    }
    let title = if existing.is_some() { tr("Edit label") } else { tr("New label") };
    let (dialog, save) = editor_dialog(title, &page);
    let (svc, d) = (service.clone(), dialog.clone());
    save.connect_clicked(move |_| {
        let l =
            NewLabel { name: name.text().to_string(), color: rgba_to_hex(&color_button.rgba()) };
        let res = match &existing {
            Some(e) => svc.store().update_label(e.id, &l),
            None => svc.store().add_label(&l),
        };
        match res {
            Ok(_) => {
                d.close();
                on_done();
                refresh_mail();
            }
            Err(rustlook_store::Error::Conflict(_)) => {
                error(&d, tr("There is already a label with that name."))
            }
            Err(e) => error(&d, &e.to_string()),
        }
    });
    dialog.present(Some(parent));
}

/// Create or change a virtual folder. `query` fills in the search of a new one.
pub fn folder_editor(
    parent: &impl IsA<gtk::Widget>,
    service: &Arc<Service>,
    existing: Option<SavedSearch>,
    query: &str,
    on_done: impl Fn() + 'static,
) {
    let c = existing
        .as_ref()
        .map(|s| s.criteria.clone())
        .unwrap_or_else(|| SearchCriteria { query: query.to_string(), ..Default::default() });
    let accounts = service.store().accounts().unwrap_or_default();
    let labels = service.store().labels().unwrap_or_default();
    let page = adw::PreferencesPage::new();
    let what = adw::PreferencesGroup::new();
    let filters = adw::PreferencesGroup::builder().title(tr("Show only")).build();
    page.add(&what);
    page.add(&filters);

    let name =
        adw::EntryRow::builder().title(tr("Name")).build().with_icon("text-x-generic-symbolic");
    if let Some(s) = &existing {
        name.set_text(&s.name);
    }
    let text = adw::EntryRow::builder()
        .title(tr("Search"))
        .text(c.query.as_str())
        .build()
        .with_icon("system-search-symbolic");
    let hint = gtk::Label::builder()
        .label(tr("Empty: every message. Accepts from:, to:, subject: and body:."))
        .wrap(true)
        .xalign(0.0)
        .css_classes(["dim-label", "caption"])
        .margin_top(6)
        .build();
    what.add(&name);
    what.add(&text);
    what.add(&hint);

    let mut account_names = vec![tr("All").to_string()];
    account_names.extend(accounts.iter().map(|a| a.email.clone()));
    let account = adw::ComboRow::builder()
        .title(tr("Account"))
        .model(&gtk::StringList::new(&account_names.iter().map(String::as_str).collect::<Vec<_>>()))
        .build()
        .with_icon("avatar-default-symbolic");
    let pos = c.account_id.and_then(|id| accounts.iter().position(|a| a.id == id));
    account.set_selected(pos.map(|p| p as u32 + 1).unwrap_or(0));
    let mut label_names = vec![tr("Any").to_string()];
    label_names.extend(labels.iter().map(|l| l.name.clone()));
    let label = adw::ComboRow::builder()
        .title(tr("Label"))
        .model(&gtk::StringList::new(&label_names.iter().map(String::as_str).collect::<Vec<_>>()))
        .build()
        .with_icon("user-bookmarks-symbolic");
    let pos = c.label_id.and_then(|id| labels.iter().position(|l| l.id == id));
    label.set_selected(pos.map(|p| p as u32 + 1).unwrap_or(0));
    let switch = |title: &str, on: bool| adw::SwitchRow::builder().title(title).active(on).build();
    let unread = switch(tr("Unread messages"), c.unread_only).with_icon("mail-unread-symbolic");
    let flagged = switch(tr("Starred"), c.flagged_only).with_icon("starred-symbolic");
    let attachments =
        switch(tr("With attachments"), c.attachments_only).with_icon("mail-attachment-symbolic");
    let days =
        adw::SpinRow::with_range(0.0, 3650.0, 1.0).with_icon("document-open-recent-symbolic");
    days.set_title(tr("From the last days"));
    days.set_subtitle(tr("0: no limit"));
    days.set_value(f64::from(c.newer_than_days.unwrap_or(0)));
    let trash =
        switch(tr("Include Trash and Junk"), c.include_trash).with_icon("user-trash-symbolic");
    filters.add(&account);
    filters.add(&label);
    filters.add(&unread);
    filters.add(&flagged);
    filters.add(&attachments);
    filters.add(&days);
    filters.add(&trash);

    let title =
        if existing.is_some() { tr("Edit virtual folder") } else { tr("New virtual folder") };
    let (dialog, save) = editor_dialog(title, &page);
    dialog.set_content_height(640);
    let (svc, d) = (service.clone(), dialog.clone());
    save.connect_clicked(move |_| {
        let pick = |row: &adw::ComboRow| (row.selected() as usize).checked_sub(1);
        let days = days.value() as u32;
        let s = NewSavedSearch {
            name: name.text().to_string(),
            criteria: SearchCriteria {
                query: text.text().trim().to_string(),
                account_id: pick(&account).and_then(|i| accounts.get(i)).map(|a| a.id),
                label_id: pick(&label).and_then(|i| labels.get(i)).map(|l| l.id),
                unread_only: unread.is_active(),
                flagged_only: flagged.is_active(),
                attachments_only: attachments.is_active(),
                newer_than_days: (days > 0).then_some(days),
                include_trash: trash.is_active(),
            },
        };
        let res = match &existing {
            Some(e) => svc.store().update_saved_search(e.id, &s),
            None => svc.store().add_saved_search(&s),
        };
        match res {
            Ok(_) => {
                d.close();
                on_done();
                refresh_mail();
            }
            Err(e) => error(&d, &e.to_string()),
        }
    });
    dialog.present(Some(parent));
}

fn confirm(parent: &impl IsA<gtk::Widget>, heading: &str, body: &str, on_yes: impl Fn() + 'static) {
    let alert = adw::AlertDialog::builder().heading(heading).body(body).build();
    alert.add_responses(&[("cancel", tr("Cancel")), ("delete", tr("Delete"))]);
    alert.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
    alert.set_default_response(Some("cancel"));
    alert.set_close_response("cancel");
    alert.connect_response(Some("delete"), move |_, _| on_yes());
    alert.present(Some(parent));
}

/// Settings in Preferences → Labels.
pub struct Prefs {
    sync_to_server: adw::SwitchRow,
    show_in_list: adw::SwitchRow,
    show_virtual: adw::SwitchRow,
    counts: adw::SwitchRow,
}

impl Prefs {
    pub fn apply(&self, c: &mut Config) {
        c.labels.sync_to_server = self.sync_to_server.is_active();
        c.labels.show_in_list = self.show_in_list.is_active();
        c.labels.show_virtual_folders = self.show_virtual.is_active();
        c.labels.virtual_unread_counts = self.counts.is_active();
    }
}

struct Lists {
    service: Arc<Service>,
    dialog: adw::PreferencesDialog,
    labels: gtk::ListBox,
    folders: gtk::ListBox,
}

/// Preferences → Labels page: settings, labels and virtual folders.
pub fn page(dialog: &adw::PreferencesDialog, service: &Arc<Service>, c: &Config) -> Prefs {
    let page = adw::PreferencesPage::builder()
        .title(tr("Labels"))
        .icon_name("user-bookmarks-symbolic")
        .build();
    dialog.add(&page);
    let l = &c.labels;
    let row = |title: &str, subtitle: &str, on: bool| {
        adw::SwitchRow::builder().title(title).subtitle(subtitle).active(on).build()
    };
    let prefs = Prefs {
        sync_to_server: row(
            tr("Store labels on the server"),
            tr("As IMAP keywords: Thunderbird and other computers can see them"),
            l.sync_to_server,
        )
        .with_icon("network-server-symbolic"),
        show_in_list: row(tr("Show labels in the list"), "", l.show_in_list)
            .with_icon("user-bookmarks-symbolic"),
        show_virtual: row(
            tr("Show virtual folders"),
            tr("In the sidebar, next to the labels"),
            l.show_virtual_folders,
        )
        .with_icon("folder-saved-search-symbolic"),
        counts: row(tr("Count unread messages in virtual folders"), "", l.virtual_unread_counts)
            .with_icon("mail-unread-symbolic"),
    };
    let options = adw::PreferencesGroup::builder().title(tr("Options")).build();
    options.add(&prefs.sync_to_server);
    options.add(&prefs.show_in_list);
    options.add(&prefs.show_virtual);
    options.add(&prefs.counts);
    page.add(&options);

    let add_button = |tooltip: &str| {
        gtk::Button::builder()
            .icon_name("list-add-symbolic")
            .tooltip_text(tooltip)
            .css_classes(["flat"])
            .valign(gtk::Align::Center)
            .build()
    };
    let labels_group = adw::PreferencesGroup::builder()
        .title(tr("Labels"))
        .description(tr(
            "Keys 1 to 9 on an open message: add or remove the label; 0: remove them all",
        ))
        .build();
    let add_label = add_button(tr("New label"));
    labels_group.set_header_suffix(Some(&add_label));
    let folders_group = adw::PreferencesGroup::builder()
        .title(tr("Virtual folders"))
        .description(tr("Saved searches shown as folders"))
        .build();
    let add_folder = add_button(tr("New virtual folder"));
    folders_group.set_header_suffix(Some(&add_folder));
    let lists = Rc::new(Lists {
        service: service.clone(),
        dialog: dialog.clone(),
        labels: gtk::ListBox::builder().css_classes(["boxed-list"]).build(),
        folders: gtk::ListBox::builder().css_classes(["boxed-list"]).build(),
    });
    lists.labels.set_selection_mode(gtk::SelectionMode::None);
    lists.folders.set_selection_mode(gtk::SelectionMode::None);
    labels_group.add(&lists.labels);
    folders_group.add(&lists.folders);
    page.add(&labels_group);
    page.add(&folders_group);
    {
        let ls = lists.clone();
        add_label.connect_clicked(move |_| {
            let again = ls.clone();
            label_editor(&ls.dialog, &ls.service, None, move || again.refresh());
        });
        let ls = lists.clone();
        add_folder.connect_clicked(move |_| {
            let again = ls.clone();
            folder_editor(&ls.dialog, &ls.service, None, "", move || again.refresh());
        });
    }
    lists.refresh();
    prefs
}

impl Lists {
    fn refresh(self: &Rc<Self>) {
        self.labels.remove_all();
        let labels = self.service.store().labels().unwrap_or_default();
        let all_labels = labels.clone();
        if labels.is_empty() {
            self.labels.append(
                &adw::ActionRow::builder()
                    .title(tr("No labels"))
                    .build()
                    .with_icon("dialog-information-symbolic"),
            );
        }
        for (i, l) in labels.into_iter().enumerate() {
            let row = adw::ActionRow::builder().title(l.name.as_str()).build();
            if i < 9 {
                row.set_subtitle(&trf!("Key {}", i + 1));
            }
            row.add_prefix(&dot(&l.color));
            let (edit, delete) = self.row_buttons(&row);
            let ls = self.clone();
            let label = l.clone();
            edit.connect_clicked(move |_| {
                let again = ls.clone();
                label_editor(&ls.dialog, &ls.service, Some(label.clone()), move || again.refresh());
            });
            let ls = self.clone();
            delete.connect_clicked(move |_| {
                let again = ls.clone();
                confirm(
                    &ls.dialog,
                    &trf!("Delete the label “{}”?", l.name),
                    tr("Messages stop showing it. Nothing is deleted on the server."),
                    move || {
                        if let Err(e) = again.service.store().delete_label(l.id) {
                            error(&again.dialog, &e.to_string());
                        }
                        again.refresh();
                        refresh_mail();
                    },
                );
            });
            self.labels.append(&row);
        }

        self.folders.remove_all();
        let folders = self.service.store().saved_searches().unwrap_or_default();
        if folders.is_empty() {
            self.folders.append(
                &adw::ActionRow::builder()
                    .title(tr("No virtual folders"))
                    .subtitle(tr("You can also save a search from the message list."))
                    .build()
                    .with_icon("dialog-information-symbolic"),
            );
        }
        for f in folders {
            let row = adw::ActionRow::builder()
                .title(f.name.as_str())
                .subtitle(describe(&f.criteria, &all_labels))
                .build();
            row.add_prefix(&gtk::Image::from_icon_name("folder-saved-search-symbolic"));
            let (edit, delete) = self.row_buttons(&row);
            let ls = self.clone();
            let folder = f.clone();
            edit.connect_clicked(move |_| {
                let again = ls.clone();
                folder_editor(&ls.dialog, &ls.service, Some(folder.clone()), "", move || {
                    again.refresh()
                });
            });
            let ls = self.clone();
            delete.connect_clicked(move |_| {
                let again = ls.clone();
                confirm(
                    &ls.dialog,
                    &trf!("Delete the virtual folder “{}”?", f.name),
                    tr("The messages are not deleted."),
                    move || {
                        if let Err(e) = again.service.store().delete_saved_search(f.id) {
                            error(&again.dialog, &e.to_string());
                        }
                        again.refresh();
                        refresh_mail();
                    },
                );
            });
            self.folders.append(&row);
        }
    }

    fn row_buttons(&self, row: &adw::ActionRow) -> (gtk::Button, gtk::Button) {
        let edit = gtk::Button::builder()
            .icon_name("document-edit-symbolic")
            .tooltip_text(tr("Edit"))
            .css_classes(["flat"])
            .valign(gtk::Align::Center)
            .build();
        let delete = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text(tr("Delete"))
            .css_classes(["flat"])
            .valign(gtk::Align::Center)
            .build();
        row.add_suffix(&edit);
        row.add_suffix(&delete);
        (edit, delete)
    }
}

/// Summary of the criteria for the Preferences list.
fn describe(c: &SearchCriteria, labels: &[Label]) -> String {
    let mut parts = Vec::new();
    if !c.query.is_empty() {
        parts.push(format!("“{}”", c.query));
    }
    if c.unread_only {
        parts.push(tr("unread").into());
    }
    if c.flagged_only {
        parts.push(tr("starred").into());
    }
    if c.attachments_only {
        parts.push(tr("with attachments").into());
    }
    if let Some(l) = c.label_id.and_then(|id| labels.iter().find(|l| l.id == id)) {
        parts.push(trf!("label {}", l.name));
    }
    if let Some(d) = c.newer_than_days {
        parts.push(trf!("last {d} days", d = d));
    }
    if parts.is_empty() { tr("All messages").into() } else { parts.join(" · ") }
}
