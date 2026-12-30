// SPDX-License-Identifier: GPL-3.0-or-later
//! Printing a message or saving it to a file: PDF, web page or text, with its headers and
//! attachment names, or exactly as it was received (.eml).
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
    File(Format),
}

/// Files that are written without the web view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Eml,
    Html,
    Text,
}

/// A message as it is shown: decrypted if it was encrypted.
struct Content {
    message: MessageSummary,
    /// What is said about its signature or encryption.
    status: Option<String>,
    text: String,
    html: Option<String>,
    files: Vec<(Option<String>, i64)>,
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
        ("mail-unread-symbolic", tr("Save as message (.eml)…"), "print.eml"),
        ("web-browser-symbolic", tr("Save as web page…"), "print.html"),
        ("text-x-generic-symbolic", tr("Save as text…"), "print.text"),
    ]);
    let button = gtk::MenuButton::builder()
        .icon_name("document-print-symbolic")
        .popover(&menu)
        .sensitive(false)
        .build();
    crate::shortcuts::tooltip(&button, tr("Print or save as…"), crate::shortcuts::Command::Print);
    button
}

/// What to do when something is chosen in the button's menu.
pub fn on_choose(button: &gtk::MenuButton, run: impl Fn(Output) + Clone + 'static) {
    let group = gio::SimpleActionGroup::new();
    for (name, output) in [
        ("printer", Output::Printer),
        ("pdf", Output::Pdf),
        ("eml", Output::File(Format::Eml)),
        ("html", Output::File(Format::Html)),
        ("text", Output::File(Format::Text)),
    ] {
        let action = gio::SimpleAction::new(name, None);
        let run = run.clone();
        action.connect_activate(move |_, _| run(output));
        group.add_action(&action);
    }
    button.insert_action_group("print", Some(&group));
}

/// Prints a message or saves it, asking where. If it is encrypted, it is decrypted, except as
/// .eml: that one is the original.
pub fn message(toasts: &adw::ToastOverlay, service: &Arc<Service>, id: i64, output: Output) {
    let (toasts, service) = (toasts.clone(), service.clone());
    glib::spawn_future_local(async move {
        let pdf = match output {
            Output::Printer => false,
            Output::Pdf => true,
            Output::File(format) => return save_file(&toasts, &service, id, format).await,
        };
        match content(&service, id).await {
            Ok(c) => platform::run(&toasts, document(&service, c), pdf).await,
            Err(e) => failed(&toasts, tr("Print"), &e),
        }
    });
}

async fn save_file(toasts: &adw::ToastOverlay, service: &Arc<Service>, id: i64, format: Format) {
    let title = tr("Save as");
    let subject = service.store().message(id).map(|m| m.subject);
    let subject = match subject {
        Ok(s) => s,
        Err(e) => return failed(toasts, title, &e.to_string()),
    };
    let (extension, mime, name) = match format {
        Format::Eml => ("eml", "message/rfc822", tr("Email message")),
        Format::Html => ("html", "text/html", tr("Web page")),
        Format::Text => ("txt", "text/plain", tr("Text")),
    };
    let parent = toasts.root().and_downcast::<gtk::Window>();
    let kind = (extension, mime, name);
    let Some(path) = ask_path(parent.as_ref(), title, &subject, kind).await else { return };
    let to = path.clone();
    let done = match format {
        Format::Eml => {
            let svc = service.clone();
            crate::run_bg(async move { svc.save_message(id, &to).await.map_err(|e| e.to_string()) })
                .await
        }
        Format::Html | Format::Text => match content(service, id).await {
            Ok(c) => {
                let data = match format {
                    Format::Text => plain_text(&c),
                    _ => document(service, c).page,
                };
                crate::run_bg(async move { std::fs::write(to, data).map_err(|e| e.to_string()) })
                    .await
            }
            Err(e) => Err(e),
        },
    };
    match done {
        Ok(()) => saved(toasts, tr("Message saved"), path),
        Err(e) => failed(toasts, title, &e),
    }
}

async fn content(service: &Arc<Service>, id: i64) -> Result<Content, String> {
    let m = service.store().message(id).map_err(|e| e.to_string())?;
    let svc = service.clone();
    let opened =
        crate::run_bg(async move { svc.open_protected(id).await.map_err(|e| e.to_string()) })
            .await?;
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
    Ok(Content { message: m, status, text: text.unwrap_or_default(), html, files })
}

fn document(service: &Service, c: Content) -> Document {
    let reading = service.settings().reading;
    // The same version of the message as in the reader.
    let body = c
        .html
        .as_ref()
        .filter(|_| reading.prefer_html || c.text.trim().is_empty())
        .cloned()
        .unwrap_or_else(|| element("div", "white-space:pre-wrap", &c.text));
    let content = header(&c) + &body;
    Document {
        page: crate::html_view::wrap_html(&content, reading.remote_images, PAGE_STYLE),
        title: c.message.subject,
    }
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

fn subject(c: &Content) -> &str {
    if c.message.subject.is_empty() { tr("(no subject)") } else { &c.message.subject }
}

/// Name and value of each line of the header that has something to say.
fn header_lines(c: &Content) -> Vec<(&'static str, String)> {
    let m = &c.message;
    let files = c.files.iter().map(|(name, size)| {
        let name = name.as_deref().unwrap_or("adjunto");
        format!("{name} ({})", crate::attachments::human_size(*size))
    });
    let mut lines = vec![
        (tr("From"), addresses(m.from.as_slice())),
        (tr("To"), addresses(&m.to)),
        (tr("Cc"), addresses(&m.cc)),
        (tr("Date"), m.date.with_timezone(&chrono::Local).format("%d/%m/%Y %H:%M").to_string()),
        (tr("Attachments"), files.collect::<Vec<_>>().join(", ")),
    ];
    lines.retain(|(_, value)| !value.is_empty());
    lines
}

fn header(c: &Content) -> String {
    let mut out = element("div", "font-size:16pt;font-weight:bold;margin-bottom:8pt", subject(c));
    for (name, value) in header_lines(c) {
        out += &element("div", "margin-bottom:2pt", &format!("{name}: {value}"));
    }
    if let Some(status) = &c.status {
        out += &element("div", "margin-top:4pt;font-style:italic", status);
    }
    out + &element("div", "border-bottom:1px solid #888;margin:8pt 0 12pt", "")
}

fn plain_text(c: &Content) -> String {
    let mut out = format!("{}: {}\n", tr("Subject"), subject(c));
    for (name, value) in header_lines(c) {
        out += &format!("{name}: {value}\n");
    }
    if let Some(status) = &c.status {
        out += &format!("{status}\n");
    }
    // Messages come with CRLF.
    out + "\n" + c.text.replace("\r\n", "\n").trim_end() + "\n"
}

fn addresses(list: &[Address]) -> String {
    let one = |a: &Address| match &a.name {
        Some(n) => format!("{n} <{}>", a.email),
        None => a.email.clone(),
    };
    list.iter().map(one).collect::<Vec<_>>().join(", ")
}

/// Name proposed for the file: the subject, without what some file system does not accept.
fn file_name(subject: &str, extension: &str) -> String {
    let name = rustlook_service::export::file_name(subject);
    format!("{}.{extension}", if name.is_empty() { tr("Message") } else { &name })
}

/// Asks where to save a file of a kind: its extension, its MIME type and what it is called.
/// `None` if cancelled.
async fn ask_path(
    parent: Option<&gtk::Window>,
    title: &str,
    subject: &str,
    (extension, mime, name): (&str, &str, &str),
) -> Option<PathBuf> {
    let filter = gtk::FileFilter::new();
    filter.set_name(Some(name));
    filter.add_mime_type(mime);
    filter.add_suffix(extension);
    gtk::FileDialog::builder()
        .title(title)
        .initial_name(file_name(subject, extension))
        .default_filter(&filter)
        .build()
        .save_future(parent)
        .await
        .ok()?
        .path()
}

async fn ask_pdf(parent: Option<&gtk::Window>, subject: &str) -> Option<PathBuf> {
    ask_path(parent, tr("Save as PDF"), subject, ("pdf", "application/pdf", "PDF")).await
}

fn saved(toasts: &adw::ToastOverlay, text: &str, path: PathBuf) {
    let toast = adw::Toast::builder().title(text).button_label(tr("Open")).build();
    let parent = toasts.root().and_downcast::<gtk::Window>();
    toast.connect_button_clicked(move |_| {
        gtk::FileLauncher::new(Some(&gio::File::for_path(&path))).launch(
            parent.as_ref(),
            gio::Cancellable::NONE,
            |r| {
                if let Err(e) = r {
                    tracing::warn!(error = %e, "could not open the file");
                }
            },
        );
    });
    toasts.add_toast(toast);
}

fn failed(parent: &impl IsA<gtk::Widget>, title: &str, error: &str) {
    tracing::error!(error, "could not print or save the message");
    let text = trf!("Could not print or save the message: {e}", e = error);
    let alert = adw::AlertDialog::new(Some(title), Some(&text));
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

    pub async fn run(toasts: &adw::ToastOverlay, doc: Document, pdf: bool) {
        let parent = toasts.root().and_downcast::<gtk::Window>();
        let path = if pdf {
            let Some(path) = ask_pdf(parent.as_ref(), &doc.title).await else { return };
            Some(path)
        } else {
            None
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
                Some(file_name(&doc.title, "pdf").trim_end_matches(".pdf")),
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
            (Ok(()), Some(path)) => saved(toasts, tr("Saved as PDF"), path),
            (Ok(()), None) => {}
            (Err(e), _) => failed(toasts, tr("Print"), &e),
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
    pub async fn run(toasts: &adw::ToastOverlay, doc: Document, pdf: bool) {
        let area = adw::Bin::builder().vexpand(true).hexpand(true).build();
        let label = if pdf { tr("Save as PDF") } else { tr("Print") };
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
        let shown = crate::native_web::show(
            &area,
            doc.page,
            crate::html_view::HOOKS,
            crate::link_address::no_judge(),
            move || {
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
            },
        );
        let (toasts, win, title) = (toasts.clone(), window.downgrade(), doc.title);
        go.connect_clicked(move |go| {
            let Some(window) = win.upgrade() else { return };
            if !pdf {
                if let Err(e) = shown.print() {
                    failed(&window, label, &e);
                }
                return;
            }
            let (go, shown, toasts, title) =
                (go.clone(), shown.clone(), toasts.clone(), title.clone());
            glib::spawn_future_local(async move {
                let Some(path) = ask_pdf(Some(window.upcast_ref()), &title).await else { return };
                go.set_sensitive(false);
                let result = shown.save_pdf(&path).await;
                go.set_sensitive(true);
                match result {
                    Ok(()) => {
                        window.close();
                        saved(&toasts, tr("Saved as PDF"), path);
                    }
                    Err(e) => failed(&window, label, &e),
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
        assert_eq!(file_name("Re: factura 12/2026", "pdf"), "Re factura 12 2026.pdf");
        assert_eq!(file_name("../../etc/passwd", "pdf"), "etc passwd.pdf");
        assert_eq!(file_name(" ..\n", "pdf"), "Message.pdf");
        assert_eq!(file_name(&"ñ".repeat(300), "pdf").chars().count(), 84);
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
        let c = Content {
            message: m,
            status: None,
            text: "Hola\r\nadiós\r\n\r\n".into(),
            html: None,
            files: vec![(Some("a&b.pdf".into()), 2048)],
        };
        let h = header(&c);
        assert!(h.contains("&lt;script&gt;") && !h.contains("<script>"));
        assert!(h.contains("Ana &lt;ana@example.com&gt;"));
        assert!(h.contains("a&amp;b.pdf (2 KB)"));
        assert!(h.contains("display:block!important;"));
        assert!(!h.contains("Cc"));
        let text = plain_text(&c);
        assert!(text.starts_with("Subject: <script>x</script>\nFrom: Ana <ana@example.com>\n"));
        assert!(text.ends_with("Attachments: a&b.pdf (2 KB)\n\nHola\nadiós\n"), "{text}");
    }
}
