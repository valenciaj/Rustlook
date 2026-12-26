// SPDX-License-Identifier: GPL-3.0-or-later
//! Dialog to export mail to files: what, in which format, and how it is going.

use crate::icons::RowIcon;
use crate::run_bg;
use adw::prelude::*;
use gtk::{gio, glib};
use rustlook_i18n::{tr, trf};
use rustlook_service::Service;
use rustlook_service::export::{ExportFormat, ExportProgress, ExportReport, ExportSource};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Unlike the usual one for saving, it cannot be mistaken for the one for archiving.
pub const ICON: &str = "media-floppy-symbolic";

/// Something that can be exported and how it is called.
pub struct Choice {
    pub source: ExportSource,
    pub name: String,
}

struct Exporter {
    service: Arc<Service>,
    dialog: adw::Dialog,
    choices: Vec<Choice>,
    options: adw::PreferencesGroup,
    what: adw::ComboRow,
    subfolders: adw::SwitchRow,
    format: adw::ComboRow,
    progress: gtk::ProgressBar,
    result: gtk::Label,
    /// Cancels the export while it is running.
    cancel: gtk::Button,
    go: gtk::Button,
    cancelled: Arc<AtomicBool>,
}

/// Opens the dialog with one of the choices already selected.
pub fn present(
    parent: &impl IsA<gtk::Widget>,
    service: &Arc<Service>,
    choices: Vec<Choice>,
    selected: usize,
) {
    let names: Vec<&str> = choices.iter().map(|c| c.name.as_str()).collect();
    let options = adw::PreferencesGroup::builder()
        .description(tr(
            "Encrypted messages stay encrypted. The rest can be read by anyone who has the files.",
        ))
        .build();
    let what = adw::ComboRow::builder()
        .title(tr("Mail"))
        .model(&gtk::StringList::new(&names))
        .selected(selected as u32)
        .build()
        .with_icon("mail-unread-symbolic");
    let subfolders = adw::SwitchRow::builder()
        .title(tr("Include its subfolders"))
        .active(true)
        .build()
        .with_icon("folder-symbolic");
    let format = adw::ComboRow::builder()
        .title(tr("Format"))
        .model(&gtk::StringList::new(&["mbox", ".eml"]))
        .build()
        .with_icon("text-x-generic-symbolic");
    options.add(&what);
    options.add(&subfolders);
    options.add(&format);

    let progress = gtk::ProgressBar::builder().show_text(true).visible(false).build();
    let result = gtk::Label::builder().wrap(true).xalign(0.0).visible(false).build();
    let cancel = gtk::Button::builder().label(tr("Cancel")).visible(false).build();
    let go = gtk::Button::builder()
        .label(tr("Choose where to save…"))
        .css_classes(["suggested-action"])
        .build();
    let buttons = gtk::Box::builder().spacing(6).halign(gtk::Align::End).build();
    buttons.append(&cancel);
    buttons.append(&go);
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .margin_top(12)
        .margin_bottom(18)
        .margin_start(18)
        .margin_end(18)
        .build();
    content.append(&options);
    content.append(&progress);
    content.append(&result);
    content.append(&buttons);
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(&content));
    let dialog =
        adw::Dialog::builder().title(tr("Export mail")).content_width(520).child(&view).build();

    let exporter = Rc::new(Exporter {
        service: service.clone(),
        dialog: dialog.clone(),
        choices,
        options,
        what,
        subfolders,
        format,
        progress,
        result,
        cancel,
        go,
        cancelled: Arc::default(),
    });
    exporter.what_changed();
    exporter.format_changed();
    let weak = Rc::downgrade(&exporter);
    exporter.what.connect_selected_notify(move |_| {
        if let Some(e) = weak.upgrade() {
            e.what_changed();
        }
    });
    let weak = Rc::downgrade(&exporter);
    exporter.format.connect_selected_notify(move |_| {
        if let Some(e) = weak.upgrade() {
            e.format_changed();
        }
    });
    let cancelled = exporter.cancelled.clone();
    exporter.cancel.connect_clicked(move |b| {
        cancelled.store(true, Ordering::Relaxed);
        b.set_sensitive(false);
    });
    let weak = Rc::downgrade(&exporter);
    exporter.go.connect_clicked(move |_| {
        if let Some(e) = weak.upgrade() {
            glib::spawn_future_local(e.start());
        }
    });
    // It lives as long as the dialog is open.
    let alive = RefCell::new(Some(exporter));
    dialog.connect_closed(move |_| drop(alive.take()));
    dialog.present(Some(parent));
}

impl Exporter {
    fn chosen(&self) -> Option<&Choice> {
        self.choices.get(self.what.selected() as usize)
    }

    fn what_changed(&self) {
        let inside = match self.chosen().map(|c| &c.source) {
            Some(ExportSource::Folder { id, .. }) => self.service.has_subfolders(*id),
            _ => Ok(false),
        };
        self.subfolders.set_visible(inside.unwrap_or(false));
    }

    fn format_changed(&self) {
        self.format.set_subtitle(match self.chosen_format() {
            ExportFormat::Mbox => {
                tr("One file per folder, with read, starred and labels. Thunderbird can open it")
            }
            ExportFormat::Eml => tr("One file per message, exactly as it was received"),
        });
    }

    fn chosen_format(&self) -> ExportFormat {
        if self.format.selected() == 0 { ExportFormat::Mbox } else { ExportFormat::Eml }
    }

    async fn start(self: Rc<Self>) {
        let Some(mut source) = self.chosen().map(|c| c.source.clone()) else { return };
        if let ExportSource::Folder { subfolders, .. } = &mut source {
            *subfolders = self.subfolders.is_visible() && self.subfolders.is_active();
        }
        let format = self.chosen_format();
        let window = self.dialog.root().and_downcast::<gtk::Window>();
        let picker = gtk::FileDialog::builder()
            .title(tr("Folder to export to"))
            .accept_label(tr("Export here"))
            .build();
        let dir = picker.select_folder_future(window.as_ref()).await;
        let Some(dir) = dir.ok().and_then(|f| f.path()) else { return };

        self.running(true);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<ExportProgress>();
        let bar = self.progress.clone();
        glib::spawn_future_local(async move {
            while let Some(p) = rx.recv().await {
                bar.set_fraction(p.done as f64 / p.total.max(1) as f64);
                let count = trf!("{done} of {total} messages", done = p.done, total = p.total);
                bar.set_text(Some(&match p.folder.as_str() {
                    "" => count,
                    folder => format!("{folder} · {count}"),
                }));
            }
        });
        let (service, cancelled) = (self.service.clone(), self.cancelled.clone());
        let result = run_bg(async move {
            let progress = move |p: ExportProgress| {
                let _ = tx.send(p);
                !cancelled.load(Ordering::Relaxed)
            };
            let r = service.export_mail(&source, format, &dir, &progress).await;
            r.map_err(|e| e.to_string())
        })
        .await;
        self.running(false);
        self.finished(result);
    }

    fn running(&self, on: bool) {
        if on {
            self.cancelled.store(false, Ordering::Relaxed);
            self.progress.set_fraction(0.0);
            self.progress.set_text(Some(tr("Starting…")));
            self.cancel.set_sensitive(true);
        }
        self.dialog.set_can_close(!on);
        self.options.set_sensitive(!on);
        self.progress.set_visible(on);
        self.cancel.set_visible(on);
        self.go.set_visible(!on);
        self.result.set_visible(false);
    }

    fn finished(&self, result: Result<ExportReport, String>) {
        for class in ["error", "warning"] {
            self.result.remove_css_class(class);
        }
        let (text, class, path) = match result {
            Ok(r) if r.cancelled => (tr("Export cancelled: nothing was saved.").into(), None, None),
            Ok(r) => {
                let warning = (r.failed > 0).then_some("warning");
                (report_text(&r), warning, r.path)
            }
            Err(e) => (trf!("Could not export: {e}", e = e), Some("error"), None),
        };
        self.result.set_label(&text);
        if let Some(class) = class {
            self.result.add_css_class(class);
        }
        self.result.set_visible(true);
        if let Some(path) = path {
            self.offer_folder(path);
        }
    }

    /// The export is done: from here one can only see it or close the dialog.
    fn offer_folder(&self, path: PathBuf) {
        self.options.set_sensitive(false);
        self.go.set_visible(false);
        let Some(buttons) = self.go.parent().and_downcast::<gtk::Box>() else { return };
        let show = gtk::Button::builder().label(tr("Show in folder")).build();
        show.connect_clicked(move |b| show_in_folder(b, &path));
        let close =
            gtk::Button::builder().label(tr("Close")).css_classes(["suggested-action"]).build();
        let dialog = self.dialog.downgrade();
        close.connect_clicked(move |_| {
            if let Some(d) = dialog.upgrade() {
                d.close();
            }
        });
        buttons.append(&show);
        buttons.append(&close);
        close.grab_focus();
    }
}

fn show_in_folder(button: &gtk::Button, path: &Path) {
    let window = button.root().and_downcast::<gtk::Window>();
    let launcher = gtk::FileLauncher::new(Some(&gio::File::for_path(path)));
    launcher.open_containing_folder(window.as_ref(), gio::Cancellable::NONE, |r| {
        if let Err(e) = r {
            tracing::warn!(error = %e, "could not open the folder");
        }
    });
}

fn report_text(r: &ExportReport) -> String {
    let mut lines = Vec::new();
    if let Some(path) = &r.path {
        lines.push(match r.exported {
            1 => trf!("Exported 1 message to {path}", path = path.display()),
            n => trf!("Exported {n} messages to {path}", n = n, path = path.display()),
        });
    }
    if r.failed > 0 {
        lines.push(trf!(
            "{n} messages could not be exported: {reason}",
            n = r.failed,
            reason = r.errors.join("; ")
        ));
    }
    lines.join("\n")
}
