// SPDX-License-Identifier: GPL-3.0-or-later
//! Printing a message or saving it as a PDF, with its headers and attachment names.
//!
//! The page is always light and follows the same rules as the reader: no JavaScript, and remote
//! images only if they are allowed in Preferences. On Linux, WebKitGTK prints it without showing
//! it. On macOS and Windows the system's web view only prints what is on screen, so a preview
//! window opens first.

use adw::prelude::*;
use gtk::{gio, glib};
use rustlook_core::{Address, MessageSummary};
use rustlook_i18n::{tr, trf};
use rustlook_service::Service;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Output {
    Printer,
    Pdf,
}

struct Document {
    title: String,
    page: String,
}

/// Button of the reader, with a menu to choose between the printer and a PDF.
pub fn button() -> gtk::MenuButton {
    let menu = crate::icons::menu(&[
        ("document-print-symbolic", tr("Print…"), "print.printer"),
        ("document-save-symbolic", tr("Save as PDF…"), "print.pdf"),
    ]);
    let button = gtk::MenuButton::builder()
        .icon_name("document-print-symbolic")
        .popover(&menu)
        .sensitive(false)
        .build();
    crate::shortcuts::tooltip(
        &button,
        tr("Print or save as PDF"),
        crate::shortcuts::Command::Print,
    );
    button
}

/// What to do when something is chosen in the button's menu.
pub fn on_choose(button: &gtk::MenuButton, run: impl Fn(Output) + Clone + 'static) {
    let group = gio::SimpleActionGroup::new();
    for (name, output) in [("printer", Output::Printer), ("pdf", Output::Pdf)] {
        let action = gio::SimpleAction::new(name, None);
        let run = run.clone();
        action.connect_activate(move |_, _| run(output));
        group.add_action(&action);
    }
    button.insert_action_group("print", Some(&group));
}

/// Prints a message or saves it as a PDF, asking where. If it is encrypted, it is decrypted.
pub fn message(toasts: &adw::ToastOverlay, service: &Arc<Service>, id: i64, output: Output) {
    let (toasts, service) = (toasts.clone(), service.clone());
    glib::spawn_future_local(async move {
        match document(&service, id).await {
            Ok(doc) => platform::run(&toasts, doc, output).await,
            Err(e) => failed(&toasts, &e),
        }
    });
}

async fn document(service: &Arc<Service>, id: i64) -> Result<Document, String> {
    let m = service.store().message(id).map_err(|e| e.to_string())?;
    let svc = service.clone();
    let opened =
        crate::run_bg(async move { svc.open_protected(id).await.map_err(|e| e.to_string()) })
            .await?;
    let reading = service.settings().reading;
    let status = opened.as_ref().map(|o| crate::secure_view::describe(&o.protection).1);
    let (text, html, files) = match opened.filter(|o| o.protection.error.is_none()) {
        Some(o) => {
            let html = o.html.map(|h| crate::attachments::inline_images_data(&h, &o.attachments));
            let files = o.attachments.into_iter().filter(|a| a.content_id.is_none());
            let files = files.map(|a| (a.filename, a.data.len() as i64)).collect();
            (o.text, html, files)
        }
        None => {
            let body = service.store().message_body(id).map_err(|e| e.to_string())?;
            let list = service.store().attachments(id).map_err(|e| e.to_string())?;
            let (text, html) = match body {
                Some(b) => (b.text, b.html),
                None => (Some(tr("(the body has not been downloaded yet)").into()), None),
            };
            let html = html.map(|h| crate::attachments::inline_images(&h, service, &list));
            let files = list.into_iter().filter(|a| a.content_id.is_none());
            (text, html, files.map(|a| (a.filename, a.size)).collect::<Vec<_>>())
        }
    };
    let text = text.unwrap_or_default();
    // The same version of the message as in the reader.
    let body = html
        .filter(|_| reading.prefer_html || text.trim().is_empty())
        .unwrap_or_else(|| element("div", "white-space:pre-wrap", &text));
    let content = header(&m, status.as_deref(), &files) + &body;
    Ok(Document {
        title: m.subject,
        page: crate::html_view::wrap_html(&content, reading.remote_images, PAGE_STYLE),
    })
}

/// Always black on white, whatever the theme.
const PAGE_STYLE: &str =
    ":root{color-scheme:light}body{color:#000;background:#fff}tr,img{break-inside:avoid}";

/// Element with escaped text. Its style cannot be changed by the message's own style sheets, so
/// that a message cannot hide or disguise who sent it.
fn element(tag: &str, style: &str, text: &str) -> String {
    let style: String = "all:initial;display:block;font-family:sans-serif;font-size:11pt;\
                         overflow-wrap:anywhere;color:#000"
        .split(';')
        .chain(style.split(';'))
        .filter(|s| !s.is_empty())
        .map(|s| format!("{s}!important;"))
        .collect();
    format!("<{tag} style=\"{style}\">{}</{tag}>", glib::markup_escape_text(text))
}

fn header(m: &MessageSummary, status: Option<&str>, files: &[(Option<String>, i64)]) -> String {
    let subject = if m.subject.is_empty() { tr("(no subject)") } else { &m.subject };
    let mut out = element("div", "font-size:16pt;font-weight:bold;margin-bottom:8pt", subject);
    let mut line = |name: &str, value: String| {
        if !value.is_empty() {
            out += &element("div", "margin-bottom:2pt", &format!("{name}: {value}"));
        }
    };
    line(tr("From"), addresses(m.from.as_slice()));
    line(tr("To"), addresses(&m.to));
    line(tr("Cc"), addresses(&m.cc));
    let date = m.date.with_timezone(&chrono::Local);
    line(tr("Date"), date.format("%d/%m/%Y %H:%M").to_string());
    let files: Vec<_> = files
        .iter()
        .map(|(name, size)| {
            let name = name.as_deref().unwrap_or("adjunto");
            format!("{name} ({})", crate::attachments::human_size(*size))
        })
        .collect();
    line(tr("Attachments"), files.join(", "));
    if let Some(status) = status {
        out += &element("div", "margin-top:4pt;font-style:italic", status);
    }
    out + &element("div", "border-bottom:1px solid #888;margin:8pt 0 12pt", "")
}

fn addresses(list: &[Address]) -> String {
    let one = |a: &Address| match &a.name {
        Some(n) => format!("{n} <{}>", a.email),
        None => a.email.clone(),
    };
    list.iter().map(one).collect::<Vec<_>>().join(", ")
}

/// Name proposed for the PDF: the subject, without what some file system does not accept.
fn file_name(subject: &str) -> String {
    let clean: String = subject
        .chars()
        .map(|c| if c.is_control() || r#"/\:*?"<>|"#.contains(c) { ' ' } else { c })
        .take(80)
        .collect();
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    let clean = clean.trim_matches(['.', ' ']);
    format!("{}.pdf", if clean.is_empty() { tr("Message") } else { clean })
}

/// Asks where to save the PDF. `None` if cancelled.
async fn ask_path(parent: Option<&gtk::Window>, title: &str) -> Option<PathBuf> {
    let filter = gtk::FileFilter::new();
    filter.set_name(Some("PDF"));
    filter.add_mime_type("application/pdf");
    filter.add_suffix("pdf");
    gtk::FileDialog::builder()
        .title(tr("Save as PDF"))
        .initial_name(file_name(title))
        .default_filter(&filter)
        .build()
        .save_future(parent)
        .await
        .ok()?
        .path()
}

fn saved(toasts: &adw::ToastOverlay, path: PathBuf) {
    let toast = adw::Toast::builder().title(tr("Saved as PDF")).button_label(tr("Open")).build();
    let parent = toasts.root().and_downcast::<gtk::Window>();
    toast.connect_button_clicked(move |_| {
        gtk::FileLauncher::new(Some(&gio::File::for_path(&path))).launch(
            parent.as_ref(),
            gio::Cancellable::NONE,
            |r| {
                if let Err(e) = r {
                    tracing::warn!(error = %e, "could not open the PDF");
                }
            },
        );
    });
    toasts.add_toast(toast);
}

fn failed(parent: &impl IsA<gtk::Widget>, error: &str) {
    tracing::error!(error, "could not print the message");
    let text = trf!("Could not print the message: {e}", e = error);
    let alert = adw::AlertDialog::new(Some(tr("Print")), Some(&text));
    alert.add_response("close", tr("Close"));
    alert.present(Some(parent));
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use std::cell::RefCell;
    use std::path::Path;
    use std::rc::Rc;
    use std::time::Duration;
    use webkit::prelude::*;

    /// Remote images that do not arrive in this time are left out.
    const LOAD_LIMIT: Duration = Duration::from_secs(20);

    pub async fn run(toasts: &adw::ToastOverlay, doc: Document, output: Output) {
        let parent = toasts.root().and_downcast::<gtk::Window>();
        let path = match output {
            Output::Printer => None,
            Output::Pdf => match ask_path(parent.as_ref(), &doc.title).await {
                Some(path) => Some(path),
                None => return,
            },
        };
        let view = crate::html_view::web_view(&doc.page);
        loaded(&view).await;
        let operation = webkit::PrintOperation::new(&view);
        if let Some(path) = &path {
            operation.set_print_settings(&pdf_settings(path));
        } else {
            let settings = gtk::PrintSettings::new();
            // Name proposed by "Print to File".
            settings.set(
                gtk::PRINT_SETTINGS_OUTPUT_BASENAME.as_str(),
                Some(file_name(&doc.title).trim_end_matches(".pdf")),
            );
            operation.set_print_settings(&settings);
        }
        let result = finish(&operation, || match &path {
            Some(_) => {
                operation.print();
                true
            }
            None => operation.run_dialog(parent.as_ref()) == webkit::PrintOperationResponse::Print,
        });
        match (result.await, path) {
            (Ok(()), Some(path)) => saved(toasts, path),
            (Ok(()), None) => {}
            (Err(e), _) => failed(toasts, &e),
        }
    }

    async fn loaded(view: &webkit::WebView) {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let id = view.connect_load_changed(move |_, event| {
            if event == webkit::LoadEvent::Finished {
                let _ = tx.send(());
            }
        });
        if view.is_loading() && glib::future_with_timeout(LOAD_LIMIT, rx.recv()).await.is_err() {
            tracing::warn!("the message takes too long to load: printing what there is");
        }
        view.disconnect(id);
    }

    /// Starts the operation and waits for it to end. `start` says whether it goes ahead.
    async fn finish(
        operation: &webkit::PrintOperation,
        start: impl FnOnce() -> bool,
    ) -> Result<(), String> {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let error: Rc<RefCell<Option<String>>> = Rc::default();
        let e = error.clone();
        operation.connect_failed(move |_, why| *e.borrow_mut() = Some(why.to_string()));
        // It is also sent after a failure.
        operation.connect_finished(move |_| {
            let _ = tx.send(());
        });
        if start() {
            rx.recv().await;
        }
        error.take().map_or(Ok(()), Err)
    }

    fn pdf_settings(path: &Path) -> gtk::PrintSettings {
        let settings = gtk::PrintSettings::new();
        // GTK's own printer, whose name is translated.
        settings.set_printer(&glib::dgettext(Some("gtk40"), "Print to File"));
        settings.set(gtk::PRINT_SETTINGS_OUTPUT_FILE_FORMAT.as_str(), Some("pdf"));
        settings.set(
            gtk::PRINT_SETTINGS_OUTPUT_URI.as_str(),
            Some(gio::File::for_path(path).uri().as_str()),
        );
        settings
    }
}

#[cfg(not(target_os = "linux"))]
mod platform {
    use super::*;

    /// Preview window with the page exactly as it will be printed.
    pub async fn run(toasts: &adw::ToastOverlay, doc: Document, output: Output) {
        let area = adw::Bin::builder().vexpand(true).hexpand(true).build();
        let label = match output {
            Output::Printer => tr("Print"),
            Output::Pdf => tr("Save as PDF"),
        };
        let go = gtk::Button::builder().label(label).css_classes(["suggested-action"]).build();
        let header = adw::HeaderBar::new();
        header.pack_end(&go);
        let content = adw::ToolbarView::new();
        content.add_top_bar(&header);
        content.set_content(Some(&area));
        let window = adw::Window::builder()
            .title(label)
            .default_width(820)
            .default_height(760)
            .modal(true)
            .content(&content)
            .build();
        window.set_transient_for(toasts.root().and_downcast::<gtk::Window>().as_ref());

        let (weak, button) = (area.downgrade(), go.downgrade());
        let shown = crate::native_web::show(&area, doc.page, crate::html_view::HOOKS, move || {
            if let Some(button) = button.upgrade() {
                button.set_sensitive(false);
            }
            if let Some(area) = weak.upgrade() {
                area.set_child(Some(
                    &adw::StatusPage::builder()
                        .icon_name("dialog-error-symbolic")
                        .title(tr("The system has no web view to print with"))
                        .build(),
                ));
            }
        });
        let (toasts, win, title) = (toasts.clone(), window.downgrade(), doc.title);
        go.connect_clicked(move |go| {
            let Some(window) = win.upgrade() else { return };
            if output == Output::Printer {
                if let Err(e) = shown.print() {
                    failed(&window, &e);
                }
                return;
            }
            let (go, shown, toasts, title) =
                (go.clone(), shown.clone(), toasts.clone(), title.clone());
            glib::spawn_future_local(async move {
                let Some(path) = ask_path(Some(window.upcast_ref()), &title).await else { return };
                go.set_sensitive(false);
                let result = shown.save_pdf(&path).await;
                go.set_sensitive(true);
                match result {
                    Ok(()) => {
                        window.close();
                        saved(&toasts, path);
                    }
                    Err(e) => failed(&window, &e),
                }
            });
        });
        window.present();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_files() {
        assert_eq!(file_name("Re: factura 12/2026"), "Re factura 12 2026.pdf");
        assert_eq!(file_name("../../etc/passwd"), "etc passwd.pdf");
        assert_eq!(file_name(" ..\n"), "Message.pdf");
        assert_eq!(file_name(&"ñ".repeat(300)).chars().count(), 84);
    }

    #[test]
    fn headers_are_escaped_and_keep_their_style() {
        let m = MessageSummary {
            id: 1,
            folder_id: 1,
            uid: 1,
            message_id: None,
            in_reply_to: None,
            references: vec![],
            subject: "<script>x</script>".into(),
            from: Some(Address { name: Some("Ana".into()), email: "ana@example.com".into() }),
            to: vec![],
            cc: vec![],
            date: Default::default(),
            flags: Default::default(),
            size: 0,
            snippet: String::new(),
            has_attachments: true,
            labels: vec![],
            snoozed_until: None,
            returned_at: None,
        };
        let h = header(&m, None, &[(Some("a&b.pdf".into()), 2048)]);
        assert!(h.contains("&lt;script&gt;") && !h.contains("<script>"));
        assert!(h.contains("Ana &lt;ana@example.com&gt;"));
        assert!(h.contains("a&amp;b.pdf (2 KB)"));
        assert!(h.contains("display:block!important;"));
        assert!(!h.contains("Cc"));
    }
}
