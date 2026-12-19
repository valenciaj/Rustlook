// SPDX-License-Identifier: GPL-3.0-or-later
//! Vista principal de correo: carpetas, lista de mensajes y lector, en la distribución
//! elegida en Preferencias (clásica, ancha o vertical, como en Thunderbird).

use crate::run_bg;
use adw::prelude::*;
use gtk::glib;
use rustlook_core::config::Layout;
use rustlook_core::{Account, Folder, FolderRole, Label, MessageSummary};

/// Entrada seleccionable de la barra lateral.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Entry {
    /// Bandejas de entrada de todas las cuentas.
    Unified,
    Folder(i64),
    /// Mensajes con una etiqueta, en todas las cuentas.
    Label(i64),
    /// Carpeta virtual (búsqueda guardada).
    Virtual(i64),
}
use rustlook_service::Service;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

struct MailView {
    service: Arc<Service>,
    accounts: RefCell<Vec<Account>>,
    toasts: adw::ToastOverlay,
    folders: gtk::ListBox,
    /// Una por fila de la barra lateral; `None` en las cabeceras de cuenta.
    entries: RefCell<Vec<Option<Entry>>>,
    messages: gtk::ListBox,
    /// Mensaje que abre cada fila (en hilos, el primero sin leer).
    message_rows: RefCell<Vec<MessageSummary>>,
    /// Conversación de cada fila (de un mensaje si no se agrupa).
    thread_rows: RefCell<Vec<rustlook_core::Thread>>,
    /// La propia vista, para las señales creadas al cargar la lista.
    this: RefCell<std::rc::Weak<MailView>>,
    /// Hilos desplegados (por su primer mensaje), para mantenerlos al recargar la lista.
    expanded: RefCell<std::collections::HashSet<String>>,
    list_page: adw::NavigationPage,
    reader_page: adw::NavigationPage,
    folders_page: adw::NavigationPage,
    /// Cabeceras de carpetas, lista y lector, para colocar los botones de la ventana.
    headers: [adw::HeaderBar; 3],
    /// Distribución aplicada ahora.
    layout: Cell<Option<Layout>>,
    reader: gtk::Box,
    current: Cell<Option<Entry>>,
    /// Conexión IDLE; se corta al cerrar la vista (p. ej. al editar la cuenta).
    idle_tasks: RefCell<Vec<tokio::task::AbortHandle>>,
    sync_button: gtk::Button,
    spinner: gtk::Spinner,
    reply_button: gtk::Button,
    actions: gtk::Box,
    unread_button: gtk::Button,
    star_button: gtk::Button,
    spam_button: gtk::Button,
    move_menu: gtk::MenuButton,
    label_menu: gtk::MenuButton,
    /// Etiquetas del mensaje abierto, bajo la cabecera.
    reader_labels: gtk::Box,
    /// Etiquetas conocidas (para pintar la lista sin consultar por fila).
    labels: RefCell<Vec<Label>>,
    search: gtk::SearchEntry,
    current_message: RefCell<Option<(MessageSummary, String)>>,
}

pub fn build(service: &Arc<Service>) -> gtk::Widget {
    let accounts = service.store().accounts().unwrap_or_default();
    let folders = gtk::ListBox::builder().css_classes(["navigation-sidebar"]).build();
    let messages = gtk::ListBox::builder().css_classes(["navigation-sidebar"]).build();
    let reader = gtk::Box::new(gtk::Orientation::Vertical, 12);
    let sync_button = gtk::Button::builder()
        .icon_name("view-refresh-symbolic")
        .tooltip_text("Sincronizar")
        .build();
    let spinner = gtk::Spinner::builder().spinning(true).visible(false).build();

    let compose_button = gtk::Button::builder()
        .icon_name("document-edit-symbolic")
        .tooltip_text("Mensaje nuevo")
        .build();
    let reply_button = gtk::Button::builder()
        .icon_name("mail-reply-sender-symbolic")
        .tooltip_text("Responder")
        .sensitive(false)
        .build();
    let actions = gtk::Box::builder().spacing(2).sensitive(false).build();
    let archive_button = gtk::Button::builder()
        .icon_name("folder-download-symbolic")
        .tooltip_text("Archivar")
        .build();
    let delete_button = gtk::Button::builder()
        .icon_name("user-trash-symbolic")
        .tooltip_text("Borrar (Supr)")
        .build();
    let unread_button = gtk::Button::builder()
        .icon_name("mail-unread-symbolic")
        .tooltip_text("Marcar como no leído")
        .build();
    let star_button =
        gtk::Button::builder().icon_name("non-starred-symbolic").tooltip_text("Destacar").build();
    let move_menu =
        gtk::MenuButton::builder().icon_name("folder-symbolic").tooltip_text("Mover a…").build();
    let label_menu = gtk::MenuButton::builder()
        .icon_name("user-bookmarks-symbolic")
        .tooltip_text("Etiquetas (teclas 1 a 9)")
        .build();
    let spam_button = gtk::Button::builder()
        .icon_name("mail-mark-junk-symbolic")
        .tooltip_text("Es spam (J)")
        .build();
    for w in [
        archive_button.upcast_ref::<gtk::Widget>(),
        delete_button.upcast_ref(),
        spam_button.upcast_ref(),
        move_menu.upcast_ref(),
        label_menu.upcast_ref(),
        unread_button.upcast_ref(),
        star_button.upcast_ref(),
    ] {
        actions.append(w);
    }
    let menu = gtk::gio::Menu::new();
    menu.append(Some("Cuentas"), Some("app.accounts"));
    menu.append(Some("Reglas"), Some("app.rules"));
    menu.append(Some("Importar correo…"), Some("app.import"));
    menu.append(Some("Programados y seguimiento"), Some("app.scheduled"));
    menu.append(Some("Preferencias"), Some("app.preferences"));
    menu.append(Some("Acerca de Rustlook"), Some("app.about"));
    let menu_button = gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .tooltip_text("Menú principal")
        .menu_model(&menu)
        .primary(true)
        .build();
    let folders_header = adw::HeaderBar::new();
    folders_header.pack_end(&menu_button);
    folders_header.pack_end(&compose_button);
    folders_header.pack_start(&sync_button);
    folders_header.pack_start(&spinner);
    let folders_page = adw::NavigationPage::builder()
        .title(match accounts.as_slice() {
            [one] => one.email.clone(),
            _ => "Rustlook".into(),
        })
        .child(&toolbar(&folders_header, &scrolled(&folders)))
        .build();
    let search = gtk::SearchEntry::builder()
        .placeholder_text("Buscar en todo el correo")
        .hexpand(true)
        .build();
    let save_search = gtk::Button::builder()
        .icon_name("folder-saved-search-symbolic")
        .tooltip_text("Guardar como carpeta virtual")
        .css_classes(["flat"])
        .build();
    let search_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    search_box.append(&search);
    search_box.append(&save_search);
    let search_bar = gtk::SearchBar::builder().child(&search_box).build();
    search_bar.connect_entry(&search);
    let search_toggle = gtk::ToggleButton::builder()
        .icon_name("system-search-symbolic")
        .tooltip_text("Buscar (Ctrl+F)")
        .build();
    search_toggle
        .bind_property("active", &search_bar, "search-mode-enabled")
        .bidirectional()
        .build();
    let list_header = adw::HeaderBar::new();
    list_header.pack_end(&search_toggle);
    let list_view = adw::ToolbarView::new();
    list_view.add_top_bar(&list_header);
    list_view.add_top_bar(&search_bar);
    list_view.set_content(Some(&scrolled(&messages)));
    let list_page = adw::NavigationPage::builder().title("Correo").child(&list_view).build();
    // Ctrl+F abre la búsqueda.
    let shortcut = gtk::ShortcutController::new();
    shortcut.set_scope(gtk::ShortcutScope::Global);
    {
        let t = search_toggle.clone();
        shortcut.add_shortcut(gtk::Shortcut::new(
            gtk::ShortcutTrigger::parse_string("<Control>f"),
            Some(gtk::CallbackAction::new(move |_, _| {
                t.set_active(true);
                glib::Propagation::Stop
            })),
        ));
    }
    list_view.add_controller(shortcut);
    let reader_header = adw::HeaderBar::new();
    reader_header.pack_start(&reply_button);
    reader_header.pack_start(&actions);
    let reader_page = adw::NavigationPage::builder()
        .title("Mensaje")
        .child(&toolbar(&reader_header, &reader))
        .build();
    let toasts = adw::ToastOverlay::new();

    let view = Rc::new(MailView {
        service: service.clone(),
        accounts: RefCell::new(accounts),
        toasts: toasts.clone(),
        folders,
        entries: RefCell::default(),
        messages,
        message_rows: RefCell::default(),
        thread_rows: RefCell::default(),
        this: RefCell::default(),
        expanded: RefCell::default(),
        list_page,
        reader_page,
        folders_page,
        headers: [folders_header, list_header, reader_header],
        layout: Cell::new(None),
        reader,
        current: Cell::new(None),
        sync_button,
        spinner,
        reply_button,
        actions,
        unread_button,
        star_button,
        spam_button,
        move_menu,
        label_menu,
        reader_labels: gtk::Box::new(gtk::Orientation::Horizontal, 6),
        labels: RefCell::default(),
        search,
        current_message: RefCell::default(),
        idle_tasks: RefCell::default(),
    });
    *view.this.borrow_mut() = Rc::downgrade(&view);

    {
        let v = view.clone();
        view.folders.connect_row_selected(move |_, row| {
            if let Some(row) = row {
                let entry = v.entries.borrow().get(row.index() as usize).copied().flatten();
                if let Some(entry) = entry {
                    v.current.set(Some(entry));
                    v.search.set_text("");
                    v.load_messages();
                }
            }
        });
    }
    {
        let v = view.clone();
        view.messages.connect_row_activated(move |_, row| {
            let m = v.message_rows.borrow().get(row.index() as usize).cloned();
            if let Some(m) = m {
                if v.in_drafts() {
                    v.clone().edit_draft(m.id);
                } else {
                    v.open_message(m, row);
                }
            }
        });
    }
    {
        let v = view.clone();
        view.sync_button.connect_clicked(move |_| v.clone().sync());
    }

    {
        let v = view.clone();
        compose_button.connect_clicked(move |_| v.clone().compose(Default::default()));
    }
    {
        let v = view.clone();
        view.reply_button.connect_clicked(move |_| {
            let current = v.current_message.borrow().clone();
            if let Some((m, body)) = current {
                let account = v.account_of_folder(m.folder_id);
                v.clone().compose_with_id(crate::compose::reply_to(&m, &body), None, account);
            }
        });
    }

    {
        let v = view.clone();
        archive_button.connect_clicked(move |_| v.clone().act(Action::Archive));
        let v = view.clone();
        delete_button.connect_clicked(move |_| v.clone().act(Action::Delete));
        let v = view.clone();
        view.unread_button.connect_clicked(move |_| v.clone().act(Action::ToggleSeen));
        let v = view.clone();
        view.star_button.connect_clicked(move |_| v.clone().act(Action::ToggleFlag));
        let v = view.clone();
        view.spam_button.connect_clicked(move |_| {
            let in_junk = v.current_in_junk();
            v.clone().act(Action::Spam(!in_junk));
        });
        // Supr borra el mensaje abierto.
        let v = view.clone();
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gtk::gdk::Key::Delete && v.current_message.borrow().is_some() {
                v.clone().act(Action::Delete);
                return glib::Propagation::Stop;
            }
            // 1…9 ponen o quitan la etiqueta N; 0 las quita todas (como Thunderbird).
            let digit = key.to_unicode().and_then(|c| c.to_digit(10));
            if let Some(d) = digit.filter(|_| v.current_message.borrow().is_some()) {
                let action = match d {
                    0 => Some(Action::ClearLabels),
                    n => v.labels.borrow().get(n as usize - 1).map(|l| Action::ToggleLabel(l.id)),
                };
                if let Some(a) = action {
                    v.clone().act(a);
                    return glib::Propagation::Stop;
                }
            }
            // J: es spam; Mayús+J: no es spam.
            let open = v.current_message.borrow().is_some();
            if open && key == gtk::gdk::Key::j {
                v.clone().act(Action::Spam(true));
                return glib::Propagation::Stop;
            }
            if open && key == gtk::gdk::Key::J {
                v.clone().act(Action::Spam(false));
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        view.messages.add_controller(keys);
    }
    {
        let v = view.clone();
        view.search.connect_search_changed(move |_| v.load_messages());
        let v = view.clone();
        save_search.connect_clicked(move |b| {
            let query = v.search.text().trim().to_string();
            crate::labels::folder_editor(b, &v.service, None, &query, || {});
        });
    }
    // Preferencias → Etiquetas pide recargar al cambiar etiquetas o carpetas virtuales.
    if let Some(app) = gtk::gio::Application::default() {
        let action = gtk::gio::SimpleAction::new(crate::labels::REFRESH_ACTION, None);
        let weak = Rc::downgrade(&view);
        action.connect_activate(move |_, _| {
            if let Some(v) = weak.upgrade() {
                v.load_folders();
            }
        });
        app.add_action(&action);
    }
    {
        let v = view.clone();
        view.search.connect_stop_search(move |e| {
            e.set_text("");
            v.load_messages();
        });
    }
    // Sincronización automática periódica.
    {
        let weak = Rc::downgrade(&view);
        // Cada minuto se mira si toca, así un cambio en Preferencias vale al momento.
        let minutes = std::cell::Cell::new(0u32);
        glib::timeout_add_seconds_local(60, move || match weak.upgrade() {
            Some(v) => {
                minutes.set(minutes.get() + 1);
                let every = v.service.settings().mail.sync_minutes;
                if every > 0 && minutes.get() >= every && v.sync_button.is_sensitive() {
                    minutes.set(0);
                    v.sync();
                }
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
    }

    // Correo nuevo al instante (IMAP IDLE); la sincronización periódica sigue de respaldo.
    {
        let (tx, mut rx) = tokio::sync::mpsc::channel::<()>(1);
        // Sin IDLE en Preferencias no se vigila la bandeja (queda la sincronización periódica).
        let ids: Vec<i64> = if view.service.settings().mail.idle {
            view.accounts.borrow().iter().map(|a| a.id).collect()
        } else {
            Vec::new()
        };
        for id in ids {
            let (svc, tx) = (view.service.clone(), tx.clone());
            let task = crate::RUNTIME.spawn(async move { svc.watch_inbox(id, tx).await });
            view.idle_tasks.borrow_mut().push(task.abort_handle());
        }
        drop(tx);
        let weak = Rc::downgrade(&view);
        glib::spawn_future_local(async move {
            while rx.recv().await.is_some() {
                let Some(v) = weak.upgrade() else { break };
                if v.sync_button.is_sensitive() {
                    v.sync();
                }
            }
        });
    }

    view.apply_layout();
    VIEWS.with(|l| l.borrow_mut().push(Rc::downgrade(&view)));
    view.load_folders();
    view.clone().sync();
    toasts.upcast()
}

thread_local! {
    /// Vistas abiertas, para cambiarles la distribución desde Preferencias.
    static VIEWS: RefCell<Vec<std::rc::Weak<MailView>>> = RefCell::default();
}

/// Aplica la distribución guardada en los ajustes a las vistas de correo abiertas.
pub fn refresh_layout() {
    let views: Vec<_> = VIEWS.with(|l| {
        let mut l = l.borrow_mut();
        l.retain(|w| w.strong_count() > 0);
        l.iter().filter_map(std::rc::Weak::upgrade).collect()
    });
    for v in views {
        v.apply_layout();
    }
}

/// Saca las páginas de los contenedores de la distribución anterior.
fn detach(w: &gtk::Widget) {
    if let Some(split) = w.downcast_ref::<adw::NavigationSplitView>() {
        for page in [split.sidebar(), split.content()].into_iter().flatten() {
            detach(page.upcast_ref());
        }
        split.set_sidebar(None::<&adw::NavigationPage>);
        split.set_content(None::<&adw::NavigationPage>);
    } else if let Some(paned) = w.downcast_ref::<gtk::Paned>() {
        for child in [paned.start_child(), paned.end_child()].into_iter().flatten() {
            detach(&child);
        }
        paned.set_start_child(None::<&gtk::Widget>);
        paned.set_end_child(None::<&gtk::Widget>);
    } else if let Some(page) = w.downcast_ref::<adw::NavigationPage>() {
        // Solo los envoltorios propios; las páginas de la vista se conservan.
        if page.tag().as_deref() == Some(WRAPPER) {
            if let Some(child) = page.child() {
                detach(&child);
            }
            page.set_child(None::<&gtk::Widget>);
        }
    }
}

const WRAPPER: &str = "rustlook-wrapper";

/// Página sin título propio que envuelve un contenedor dentro de un `NavigationSplitView`.
fn wrapper(child: &impl IsA<gtk::Widget>) -> adw::NavigationPage {
    adw::NavigationPage::builder().title("Rustlook").tag(WRAPPER).child(child).build()
}

/// Panel dividido que, la primera vez que tiene tamaño, da `fraction` al primer hijo.
fn paned(
    orientation: gtk::Orientation,
    start: &impl IsA<gtk::Widget>,
    end: &impl IsA<gtk::Widget>,
    fraction: f64,
) -> gtk::Paned {
    let p = gtk::Paned::builder()
        .orientation(orientation)
        .start_child(start)
        .end_child(end)
        .shrink_start_child(false)
        .shrink_end_child(false)
        .wide_handle(true)
        .build();
    let placed = Cell::new(false);
    p.connect_max_position_notify(move |p| {
        let max = p.max_position();
        if !placed.get() && max > 0 && max < i32::MAX {
            placed.set(true);
            p.set_position((f64::from(max) * fraction) as i32);
        }
    });
    p
}

impl Drop for MailView {
    fn drop(&mut self) {
        for t in self.idle_tasks.take() {
            t.abort();
        }
    }
}

impl MailView {
    /// Coloca carpetas, lista y lector según la distribución elegida.
    fn apply_layout(&self) {
        let layout = self.service.settings().view.layout;
        if self.layout.get() == Some(layout) {
            return;
        }
        self.layout.set(Some(layout));
        if let Some(old) = self.toasts.child() {
            detach(&old);
            self.toasts.set_child(None::<&gtk::Widget>);
        }
        let (folders, list, reader) = (&self.folders_page, &self.list_page, &self.reader_page);
        // Botones de la ventana: a la izquierda en el panel de arriba a la izquierda y a la
        // derecha en el de arriba a la derecha. En tres columnas los coloca el NavigationSplitView.
        let [fh, lh, rh] = &self.headers;
        let buttons = |h: &adw::HeaderBar, start: bool, end: bool| {
            h.set_show_start_title_buttons(start);
            h.set_show_end_title_buttons(end);
        };
        let root: gtk::Widget = match layout {
            Layout::Vertical => {
                buttons(fh, true, true);
                buttons(lh, true, true);
                buttons(rh, true, true);
                let inner = adw::NavigationSplitView::builder()
                    .sidebar(list)
                    .content(reader)
                    .sidebar_width_fraction(0.4)
                    .max_sidebar_width(480.0)
                    .build();
                adw::NavigationSplitView::builder()
                    .sidebar(folders)
                    .content(&wrapper(&inner))
                    .build()
                    .upcast()
            }
            Layout::Classic => {
                buttons(fh, true, true);
                buttons(lh, true, true);
                buttons(rh, false, false);
                let right = paned(gtk::Orientation::Vertical, list, reader, 0.4);
                adw::NavigationSplitView::builder()
                    .sidebar(folders)
                    .content(&wrapper(&right))
                    .build()
                    .upcast()
            }
            Layout::Wide => {
                buttons(fh, true, false);
                buttons(lh, false, true);
                buttons(rh, false, false);
                let top = paned(gtk::Orientation::Horizontal, folders, list, 0.22);
                paned(gtk::Orientation::Vertical, &top, reader, 0.4).upcast()
            }
        };
        self.toasts.set_child(Some(&root));
    }

    fn compose(self: Rc<Self>, draft: rustlook_core::OutgoingMessage) {
        let account = self.default_account();
        self.compose_with_id(draft, None, account);
    }

    /// Notificación de escritorio si la ventana no está en primer plano.
    fn notify_new_mail(&self, title: &str) {
        let n = self.service.settings().notifications;
        if !n.enabled {
            return;
        }
        let window = self.toasts.root().and_downcast::<gtk::Window>();
        if n.only_when_inactive && window.as_ref().is_some_and(|w| w.is_active()) {
            return;
        }
        let Some(app) = gtk::gio::Application::default() else { return };
        let latest = self.service.store().messages_by_role(FolderRole::Inbox, 1, 0);
        let body = latest.ok().and_then(|l| l.into_iter().next()).map(|m| {
            let from = m.from.map(|a| a.name.unwrap_or(a.email)).unwrap_or_default();
            format!("{from}: {}", m.subject)
        });
        let n = gtk::gio::Notification::new(title);
        if let Some(body) = body {
            n.set_body(Some(&body));
        }
        n.set_icon(&gtk::gio::ThemedIcon::new(crate::APP_ID));
        n.set_default_action("app.activate");
        app.send_notification(Some("correo-nuevo"), &n);
    }

    /// Cuenta de una carpeta (para responder o mover desde la cuenta correcta).
    fn account_of_folder(&self, folder_id: i64) -> i64 {
        let folder = self.service.store().folder(folder_id);
        folder.map(|f| f.account_id).unwrap_or_else(|_| self.default_account())
    }

    /// Cuenta de la carpeta abierta, o la primera.
    fn default_account(&self) -> i64 {
        if let Some(Entry::Folder(id)) = self.current.get() {
            let folder = self.service.store().folder(id);
            if let Ok(f) = folder {
                return f.account_id;
            }
        }
        self.accounts.borrow().first().map(|a| a.id).unwrap_or_default()
    }

    fn compose_with_id(
        self: Rc<Self>,
        draft: rustlook_core::OutgoingMessage,
        id: Option<String>,
        account_id: i64,
    ) {
        let v = self.clone();
        crate::compose::present(&self.toasts, &self.service, account_id, draft, id, move |toast| {
            v.toasts.add_toast(toast);
            v.clone().sync();
        });
    }

    /// ¿La carpeta abierta es la de borradores?
    fn in_drafts(&self) -> bool {
        let Some(Entry::Folder(id)) = self.current.get() else { return false };
        let folder = self.service.store().folder(id);
        folder.map(|f| f.role == Some(FolderRole::Drafts)).unwrap_or(false)
    }

    /// Abre un borrador guardado en el redactor para seguir con él.
    fn edit_draft(self: Rc<Self>, message_id: i64) {
        let opened = self.service.open_draft(message_id);
        match opened {
            Ok((draft, id)) => {
                let folder = self.service.store().message(message_id).map(|m| m.folder_id);
                let account = folder.map(|f| self.account_of_folder(f));
                let account = account.unwrap_or_else(|_| self.default_account());
                self.compose_with_id(draft, id, account)
            }
            Err(e) => self
                .toasts
                .add_toast(adw::Toast::new(&format!("No se pudo abrir el borrador: {e}"))),
        }
    }

    fn sync(self: Rc<Self>) {
        self.sync_button.set_sensitive(false);
        self.spinner.set_visible(true);
        let accounts: Vec<(i64, String)> =
            self.accounts.borrow().iter().map(|a| (a.id, a.email.clone())).collect();
        let svc = self.service.clone();
        glib::spawn_future_local(async move {
            // Una cuenta que falla no impide sincronizar las demás.
            let res = run_bg(async move {
                let (mut new_messages, mut archived, mut errors) = (0, 0, Vec::new());
                for (id, email) in accounts {
                    match svc.sync_account(id).await {
                        Ok(r) => {
                            new_messages += r.new_messages;
                            archived += r.archived;
                        }
                        Err(e) => errors.push(format!("{email}: {e}")),
                    }
                }
                (new_messages, archived, errors)
            })
            .await;
            self.sync_button.set_sensitive(true);
            self.spinner.set_visible(false);
            let (new_messages, archived, errors) = res;
            self.load_folders();
            if archived > 0 {
                self.load_messages();
                self.toasts.add_toast(adw::Toast::new(&match archived {
                    1 => "1 mensaje antiguo archivado".to_string(),
                    n => format!("{n} mensajes antiguos archivados"),
                }));
            }
            if new_messages > 0 {
                let msg = match new_messages {
                    1 => "1 mensaje nuevo".to_string(),
                    n => format!("{n} mensajes nuevos"),
                };
                self.toasts.add_toast(adw::Toast::new(&msg));
                self.notify_new_mail(&msg);
            }
            for e in errors {
                self.toasts.add_toast(
                    adw::Toast::builder()
                        .title(format!("Error al sincronizar {e}"))
                        .timeout(8)
                        .build(),
                );
            }
        });
    }

    fn load_folders(&self) {
        let accounts = self.service.store().accounts().unwrap_or_default();
        let multi = accounts.len() > 1;
        self.folders.remove_all();
        let mut entries = Vec::new();
        if multi {
            self.folders.append(&unified_row(&self.service));
            entries.push(Some(Entry::Unified));
        }
        for a in &accounts {
            if multi {
                self.folders.append(&section_header(&a.email));
                entries.push(None);
            }
            for f in self.service.store().folders(a.id).unwrap_or_default() {
                self.folders.append(&folder_row(&f));
                entries.push(Some(Entry::Folder(f.id)));
            }
        }
        let labels = self.service.store().labels().unwrap_or_default();
        if !labels.is_empty() {
            self.folders.append(&section_header("Etiquetas"));
            entries.push(None);
            for l in &labels {
                self.folders.append(&gtk::ListBoxRow::builder().child(&label_content(l)).build());
                entries.push(Some(Entry::Label(l.id)));
            }
        }
        *self.labels.borrow_mut() = labels;
        let settings = self.service.settings().labels;
        let virtual_folders = self.service.store().saved_searches().unwrap_or_default();
        if settings.show_virtual_folders && !virtual_folders.is_empty() {
            self.folders.append(&section_header("Carpetas virtuales"));
            entries.push(None);
            for f in &virtual_folders {
                let content = virtual_content(&self.service, f, settings.virtual_unread_counts);
                self.folders.append(&gtk::ListBoxRow::builder().child(&content).build());
                entries.push(Some(Entry::Virtual(f.id)));
            }
        }
        *self.accounts.borrow_mut() = accounts;
        let selected = self
            .current
            .get()
            .filter(|c| entries.contains(&Some(*c)))
            .or_else(|| entries.iter().flatten().next().copied());
        let pos = selected.and_then(|s| entries.iter().position(|e| *e == Some(s)));
        *self.entries.borrow_mut() = entries;
        match pos {
            Some(pos) => {
                self.current.set(selected);
                self.folders.select_row(self.folders.row_at_index(pos as i32).as_ref());
                // select_row no emite la señal si ya estaba seleccionada.
                self.load_messages();
            }
            None => self.load_messages(),
        }
    }

    fn load_messages(&self) {
        let query = self.search.text();
        let query = query.trim();
        let page = i64::from(self.service.settings().mail.page_size);
        let store = self.service.store();
        let (list, empty) = if !query.is_empty() {
            self.list_page.set_title("Resultados");
            let r = store.search(query, None, page).unwrap_or_default();
            (r, "Sin resultados")
        } else if let Some(Entry::Unified) = self.current.get() {
            self.list_page.set_title(UNIFIED_TITLE);
            (store.messages_by_role(FolderRole::Inbox, page, 0).unwrap_or_default(), "Sin mensajes")
        } else if let Some(Entry::Folder(folder_id)) = self.current.get() {
            if let Ok(f) = store.folder(folder_id) {
                self.list_page.set_title(&display_name(&f));
            }
            (store.messages(folder_id, page, 0).unwrap_or_default(), "Carpeta vacía")
        } else if let Some(Entry::Label(id)) = self.current.get() {
            if let Ok(l) = store.label(id) {
                self.list_page.set_title(&l.name);
            }
            (
                store.messages_with_label(id, page).unwrap_or_default(),
                "Sin mensajes con esta etiqueta",
            )
        } else if let Some(Entry::Virtual(id)) = self.current.get() {
            match store.saved_search(id) {
                Ok(f) => {
                    self.list_page.set_title(&f.name);
                    (store.find_messages(&f.criteria, page).unwrap_or_default(), "Sin mensajes")
                }
                Err(_) => (Vec::new(), "Sin mensajes"),
            }
        } else {
            (Vec::new(), "Carpeta vacía")
        };
        drop(store);
        self.messages.remove_all();
        let labels = self.labels.borrow();
        let shown: &[Label] =
            if self.service.settings().labels.show_in_list { &labels } else { &[] };
        // Las búsquedas y los borradores no se agrupan en conversaciones.
        let threads = if query.is_empty() && !self.in_drafts() {
            crate::thread_view::group(&self.service, list)
        } else {
            crate::thread_view::group_none(list)
        };
        let mut expanders = Vec::new();
        for t in &threads {
            let row = message_row(&crate::thread_view::row_summary(t), shown);
            crate::thread_view::add_badge(&row, t);
            if let Some(b) = crate::thread_view::add_expander(&self.service, &row, t) {
                let (weak, r) = (self.this.borrow().clone(), row.clone());
                b.connect_toggled(move |b| {
                    if let Some(v) = weak.upgrade() {
                        v.toggle_thread(&r, b.is_active());
                    }
                });
                expanders.push((b, crate::thread_view::key(t)));
            }
            self.messages.append(&row);
        }
        let list = threads.iter().map(crate::thread_view::to_open).collect();
        *self.thread_rows.borrow_mut() = threads;
        drop(labels);
        self.messages.set_placeholder(Some(
            &adw::StatusPage::builder().title(empty).icon_name("folder-symbolic").build(),
        ));
        *self.message_rows.borrow_mut() = list;
        let all = self.service.settings().threads.expanded;
        for (b, key) in expanders {
            if all || self.expanded.borrow().contains(&key) {
                b.set_active(true);
            }
        }
        // Al recargar (p. ej. tras sincronizar) sigue marcado el mensaje abierto.
        let open = self.current_message.borrow().as_ref().map(|(m, _)| m.id);
        let pos = open.and_then(|id| {
            let rows = self.message_rows.borrow();
            // De abajo arriba: en un hilo desplegado, la fila propia del mensaje.
            rows.iter().rposition(|m| m.id == id)
        });
        match pos {
            Some(i) => self.messages.select_row(self.messages.row_at_index(i as i32).as_ref()),
            None => self.messages.unselect_all(),
        }
    }

    /// Vista anidada: mete (o quita) bajo la fila del hilo una fila por mensaje,
    /// en árbol. Las filas nuevas abren su mensaje como cualquier otra.
    fn toggle_thread(&self, row: &gtk::ListBoxRow, open: bool) {
        let idx = row.index();
        if idx < 0 {
            return;
        }
        let Some(t) = self.thread_rows.borrow().get(idx as usize).cloned() else { return };
        let at = idx as usize + 1;
        let key = crate::thread_view::key(&t);
        if open {
            self.expanded.borrow_mut().insert(key);
            let tree = crate::thread_view::full_thread(&self.service, &t);
            let mut rows = self.message_rows.borrow_mut();
            let mut threads = self.thread_rows.borrow_mut();
            for (k, (depth, m, folder)) in tree.into_iter().enumerate() {
                let child = crate::thread_view::child_row(depth, &m, folder.as_deref());
                self.messages.insert(&child, (at + k) as i32);
                rows.insert(at + k, m);
                threads.insert(at + k, t.clone());
            }
        } else {
            self.expanded.borrow_mut().remove(&key);
            // Se quitan las filas desplegadas que siguen a la del hilo.
            loop {
                let Some(child) = self.messages.row_at_index(at as i32) else { break };
                if !child.has_css_class("thread-child") {
                    break;
                }
                self.messages.remove(&child);
                self.message_rows.borrow_mut().remove(at);
                self.thread_rows.borrow_mut().remove(at);
            }
        }
    }

    fn open_message(self: &Rc<Self>, m: MessageSummary, row: &gtk::ListBoxRow) {
        self.reader_page.set_title(&m.subject);
        while let Some(child) = self.reader.first_child() {
            self.reader.remove(&child);
        }
        self.reader.set_margin_top(18);
        self.reader.set_margin_bottom(18);
        self.reader.set_margin_start(18);
        self.reader.set_margin_end(18);

        let subject = gtk::Label::builder()
            .label(if m.subject.is_empty() { "(sin asunto)" } else { &m.subject })
            .wrap(true)
            .xalign(0.0)
            .selectable(true)
            .css_classes(["title-2"])
            .build();
        let from = m
            .from
            .as_ref()
            .map(|a| match &a.name {
                Some(n) => format!("{n} <{}>", a.email),
                None => a.email.clone(),
            })
            .unwrap_or_default();
        let to = m.to.iter().map(|a| a.email.as_str()).collect::<Vec<_>>().join(", ");
        let meta = gtk::Label::builder()
            .label(format!(
                "De: {from}\nPara: {to}\nFecha: {}",
                m.date.with_timezone(&chrono::Local).format("%d/%m/%Y %H:%M")
            ))
            .xalign(0.0)
            .wrap(true)
            .selectable(true)
            .css_classes(["dim-label"])
            .build();
        let body = self.service.store().message_body(m.id).ok().flatten();
        let atts = self.service.store().attachments(m.id).unwrap_or_default();
        let reading = self.service.settings().reading;
        let (text, html) = match body {
            // Sin HTML preferido se muestra el texto, salvo que no lo haya.
            Some(b) => {
                let text = b.text.unwrap_or_default();
                let html = b.html.filter(|_| reading.prefer_html || text.trim().is_empty());
                (text, html)
            }
            None => ("(el cuerpo aún no se ha descargado)".into(), None),
        };
        *self.current_message.borrow_mut() = Some((m.clone(), text.clone()));
        self.reply_button.set_sensitive(true);
        self.actions.set_sensitive(true);
        // Al abrirlo se marca como leído (si así está configurado).
        let mark = reading.mark_read_on_open;
        self.update_action_icons(&rustlook_core::Flags { seen: m.flags.seen || mark, ..m.flags });
        self.move_menu.set_popover(Some(&self.move_popover(m.folder_id)));
        self.label_menu.set_popover(Some(&self.label_popover(&m.labels)));
        let body_view: gtk::Widget = match html {
            Some(html) => {
                let html = crate::attachments::inline_images(&html, &self.service, &atts);
                crate::html_view::new(&html, reading.remote_images).upcast()
            }
            None => {
                let buffer = gtk::TextBuffer::new(None);
                buffer.set_text(&text);
                let tv = gtk::TextView::builder()
                    .buffer(&buffer)
                    .editable(false)
                    .cursor_visible(false)
                    .wrap_mode(gtk::WrapMode::WordChar)
                    .css_classes([crate::appearance::PLAIN_BODY_CLASS])
                    .build();
                scrolled(&tv).upcast()
            }
        };
        self.reader.append(&subject);
        self.reader.append(&meta);
        self.show_reader_labels(&m.labels);
        self.reader.append(&self.reader_labels);
        let listed = self
            .thread_rows
            .borrow()
            .get(row.index() as usize)
            .map(|t| t.messages.clone())
            .unwrap_or_default();
        let on_open: Rc<dyn Fn(MessageSummary)> = {
            let (v, row) = (self.clone(), row.clone());
            Rc::new(move |other| {
                // Se abre después: la tira que llama se destruye al abrir otro mensaje.
                let (v, row) = (v.clone(), row.clone());
                glib::idle_add_local_once(move || v.open_message(other, &row));
            })
        };
        if let Some(strip) = crate::thread_view::strip(&self.service, &m, &listed, on_open) {
            self.reader.append(&strip);
        }
        self.reader.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        // Lo que sigue se sustituye si el mensaje viene firmado o cifrado.
        let slot = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .vexpand(true)
            .build();
        if let Some(bar) = crate::attachments::bar(&self.service, &atts) {
            slot.append(&bar);
        }
        slot.append(&body_view);
        self.reader.append(&slot);
        self.open_protected(m.id, &slot, reading.prefer_html, reading.remote_images);

        if !m.flags.seen && mark {
            // En un hilo, la fila sigue en negrita mientras quede algo sin leer.
            // Cada fila desplegada guarda su copia del hilo: se actualizan todas.
            let thread_unread = {
                let mut threads = self.thread_rows.borrow_mut();
                for t in threads.iter_mut() {
                    crate::thread_view::mark_seen(Some(t), m.id);
                }
                threads.get(row.index() as usize).map(|t| t.unread).unwrap_or(0)
            };
            // La fila del hilo: la misma o, en la vista anidada, la de encima.
            let mut thread_row = Some(row.clone());
            if row.has_css_class("thread-child") {
                crate::thread_view::mark_child_read(row);
                let mut i = row.index();
                thread_row = None;
                while i > 0 {
                    i -= 1;
                    match self.messages.row_at_index(i) {
                        Some(r) if r.has_css_class("thread-child") => continue,
                        r => {
                            thread_row = r;
                            break;
                        }
                    }
                }
            }
            if let Some(row) = thread_row.filter(|_| thread_unread == 0) {
                row.remove_css_class("unread");
                if let Some(child) = row.child() {
                    child.remove_css_class("unread");
                    set_bold(&child, false);
                }
            }
            let flags = rustlook_core::Flags { seen: true, ..m.flags };
            let (svc, id) = (self.service.clone(), m.id);
            let v = self.clone();
            glib::spawn_future_local(async move {
                let res = run_bg(async move {
                    svc.set_message_flags(id, flags).await.map_err(|e| e.to_string())
                })
                .await;
                if let Err(e) = res {
                    tracing::warn!(error = %e, "no se pudo marcar como leído en el servidor");
                }
                v.refresh_folder_counts();
            });
        }
    }

    /// Si el mensaje viene firmado o cifrado, lo abre en segundo plano y pone
    /// el estado y el contenido descifrado en `slot`.
    fn open_protected(self: &Rc<Self>, id: i64, slot: &gtk::Box, prefer_html: bool, remote: bool) {
        let (svc, v, slot) = (self.service.clone(), self.clone(), slot.clone());
        glib::spawn_future_local(async move {
            let s2 = svc.clone();
            let r =
                run_bg(async move { s2.open_protected(id).await.map_err(|e| e.to_string()) }).await;
            // ¿Sigue abierto el mismo mensaje?
            if v.current_message.borrow().as_ref().map(|(m, _)| m.id) != Some(id) {
                return;
            }
            let opened = match r {
                Ok(Some(o)) => o,
                Ok(None) => return,
                Err(e) => {
                    tracing::warn!(error = %e, "no se pudo abrir el mensaje protegido");
                    return;
                }
            };
            let banner = crate::secure_view::banner(&opened.protection);
            if opened.protection.error.is_some() {
                slot.prepend(&banner);
                return;
            }
            while let Some(c) = slot.first_child() {
                slot.remove(&c);
            }
            slot.append(&banner);
            if let Some(bar) = crate::attachments::bar_data(&opened.attachments) {
                slot.append(&bar);
            }
            let text = opened.text.clone().unwrap_or_default();
            let html = opened.html.filter(|_| prefer_html || text.trim().is_empty());
            let body: gtk::Widget = match html {
                Some(h) => {
                    let h = crate::attachments::inline_images_data(&h, &opened.attachments);
                    crate::html_view::new(&h, remote).upcast()
                }
                None => {
                    let buffer = gtk::TextBuffer::new(None);
                    buffer.set_text(&text);
                    let tv = gtk::TextView::builder()
                        .buffer(&buffer)
                        .editable(false)
                        .cursor_visible(false)
                        .wrap_mode(gtk::WrapMode::WordChar)
                        .css_classes([crate::appearance::PLAIN_BODY_CLASS])
                        .build();
                    scrolled(&tv).upcast()
                }
            };
            slot.append(&body);
            // Responder cita el texto descifrado.
            if let Some((_, t)) = v.current_message.borrow_mut().as_mut() {
                *t = text;
            }
        });
    }

    /// ¿El mensaje abierto está en Correo no deseado?
    fn current_in_junk(&self) -> bool {
        let Some(folder) = self.current_message.borrow().as_ref().map(|(m, _)| m.folder_id) else {
            return false;
        };
        let role = self.service.store().folder(folder).ok().and_then(|f| f.role);
        role == Some(rustlook_core::FolderRole::Junk)
    }

    fn update_action_icons(&self, f: &rustlook_core::Flags) {
        let junk = self.current_in_junk();
        self.spam_button.set_icon_name(if junk {
            "mail-mark-notjunk-symbolic"
        } else {
            "mail-mark-junk-symbolic"
        });
        self.spam_button.set_tooltip_text(Some(if junk {
            "No es spam (Mayús+J)"
        } else {
            "Es spam (J)"
        }));
        let seen = f.seen;
        self.unread_button.set_icon_name(if seen {
            "mail-unread-symbolic"
        } else {
            "mail-read-symbolic"
        });
        self.unread_button.set_tooltip_text(Some(if seen {
            "Marcar como no leído"
        } else {
            "Marcar como leído"
        }));
        self.star_button.set_icon_name(if f.flagged {
            "starred-symbolic"
        } else {
            "non-starred-symbolic"
        });
        self.star_button.set_tooltip_text(Some(if f.flagged {
            "Quitar destacado"
        } else {
            "Destacar"
        }));
    }

    fn move_popover(self: &Rc<Self>, current: i64) -> gtk::Popover {
        let list = gtk::ListBox::builder().css_classes(["navigation-sidebar"]).build();
        let account = self.account_of_folder(current);
        let folders: Vec<_> = self
            .service
            .store()
            .folders(account)
            .unwrap_or_default()
            .into_iter()
            .filter(|f| f.id != current)
            .collect();
        for f in &folders {
            list.append(&gtk::Label::builder().label(display_name(f)).xalign(0.0).build());
        }
        let popover = gtk::Popover::builder().child(&list).build();
        let v = self.clone();
        let p = popover.clone();
        list.connect_row_activated(move |_, row| {
            if let Some(f) = folders.get(row.index() as usize) {
                p.popdown();
                v.clone().act(Action::Move(f.id));
            }
        });
        popover
    }

    /// Ejecuta una acción sobre el mensaje abierto, en segundo plano.
    fn act(self: Rc<Self>, action: Action) {
        let Some((m, _)) = self.current_message.borrow().clone() else { return };
        // Estado actual: tras abrirlo, el mensaje está leído.
        let current = self.service.store().message(m.id).map(|x| x.flags).unwrap_or(m.flags);
        let svc = self.service.clone();
        let id = m.id;
        self.actions.set_sensitive(false);
        let (done_msg, removes) = match action {
            Action::Archive => ("Archivado", true),
            Action::Delete => ("Borrado", true),
            Action::Move(_) => ("Movido", true),
            Action::Spam(true) => ("Movido a correo no deseado. El filtro ha aprendido.", true),
            Action::Spam(false) => {
                ("Devuelto a la bandeja de entrada. El filtro ha aprendido.", true)
            }
            Action::ToggleSeen
            | Action::ToggleFlag
            | Action::ToggleLabel(_)
            | Action::ClearLabels => ("", false),
        };
        glib::spawn_future_local(async move {
            let res = run_bg(async move {
                match action {
                    Action::Archive => svc.archive_message(id).await,
                    Action::Delete => svc.delete_message(id).await,
                    Action::Move(f) => svc.move_message(id, f).await,
                    Action::Spam(is_spam) => svc.mark_spam(id, is_spam).await,
                    Action::ToggleSeen => {
                        svc.set_message_flags(
                            id,
                            rustlook_core::Flags { seen: !current.seen, ..current },
                        )
                        .await
                    }
                    Action::ToggleFlag => {
                        svc.set_message_flags(
                            id,
                            rustlook_core::Flags { flagged: !current.flagged, ..current },
                        )
                        .await
                    }
                    Action::ToggleLabel(l) => svc.toggle_message_label(id, l).await.map(|_| ()),
                    Action::ClearLabels => svc.set_message_labels(id, &[]).await,
                }
                .map_err(|e| e.to_string())
            })
            .await;
            self.actions.set_sensitive(true);
            match res {
                Err(e) => self.toasts.add_toast(adw::Toast::builder().title(e).timeout(6).build()),
                Ok(()) if removes => {
                    self.clear_reader();
                    self.load_messages();
                    self.refresh_folder_counts();
                    self.toasts.add_toast(adw::Toast::new(done_msg));
                }
                Ok(()) => {
                    // Ojo: no encadenar con otro store() dentro del if-let (el guard
                    // temporal vive todo el bloque y bloquearía el mutex).
                    let updated = self.service.store().message(id);
                    if let Ok(updated) = updated {
                        self.update_action_icons(&updated.flags);
                        self.show_reader_labels(&updated.labels);
                        self.label_menu.set_popover(Some(&self.label_popover(&updated.labels)));
                        let body = self
                            .service
                            .store()
                            .message_body(id)
                            .ok()
                            .flatten()
                            .and_then(|b| b.text)
                            .unwrap_or_default();
                        *self.current_message.borrow_mut() = Some((updated, body));
                    }
                    self.load_messages();
                    // La lista se ha rehecho: vuelve a marcar el mensaje abierto.
                    let pos = self.message_rows.borrow().iter().position(|m| m.id == id);
                    if let Some(row) = pos.and_then(|p| self.messages.row_at_index(p as i32)) {
                        self.messages.select_row(Some(&row));
                    }
                    self.refresh_folder_counts();
                }
            }
        });
    }

    /// Etiquetas del mensaje abierto bajo la cabecera.
    fn show_reader_labels(&self, ids: &[i64]) {
        while let Some(c) = self.reader_labels.first_child() {
            self.reader_labels.remove(&c);
        }
        let chips = crate::labels::chips(&self.labels.borrow(), ids, false);
        self.reader_labels.set_visible(chips.is_some());
        if let Some(c) = chips {
            self.reader_labels.append(&c);
        }
    }

    /// Menú de etiquetas del mensaje abierto: una casilla por etiqueta.
    fn label_popover(self: &Rc<Self>, current: &[i64]) -> gtk::Popover {
        let list = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let popover = gtk::Popover::builder().child(&list).build();
        for (i, l) in self.labels.borrow().iter().enumerate() {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            row.append(&crate::labels::dot(&l.color));
            row.append(&gtk::Label::builder().label(&l.name).xalign(0.0).hexpand(true).build());
            if i < 9 {
                row.append(
                    &gtk::Label::builder()
                        .label((i + 1).to_string())
                        .css_classes(["dim-label", "caption"])
                        .build(),
                );
            }
            let check =
                gtk::CheckButton::builder().child(&row).active(current.contains(&l.id)).build();
            let (v, id, p) = (self.clone(), l.id, popover.clone());
            check.connect_toggled(move |_| {
                p.popdown();
                v.clone().act(Action::ToggleLabel(id));
            });
            list.append(&check);
        }
        list.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        let manage = gtk::Button::builder()
            .label("Gestionar etiquetas…")
            .css_classes(["flat"])
            .action_name("app.preferences")
            .build();
        list.append(&manage);
        popover
    }

    fn clear_reader(&self) {
        while let Some(child) = self.reader.first_child() {
            self.reader.remove(&child);
        }
        self.reader_page.set_title("Mensaje");
        *self.current_message.borrow_mut() = None;
        self.reply_button.set_sensitive(false);
        self.actions.set_sensitive(false);
        self.update_action_icons(&rustlook_core::Flags { seen: true, ..Default::default() });
    }

    /// Actualiza los contadores de no leídos sin perder la selección.
    fn refresh_folder_counts(&self) {
        for (i, e) in self.entries.borrow().iter().enumerate() {
            let Some(row) = self.folders.row_at_index(i as i32) else { continue };
            match e {
                Some(Entry::Unified) => row.set_child(Some(&unified_content(&self.service))),
                Some(Entry::Folder(id)) => {
                    let folder = self.service.store().folder(*id);
                    if let Ok(f) = folder {
                        row.set_child(Some(&folder_content(&f)));
                    }
                }
                Some(Entry::Virtual(id)) => {
                    let counts = self.service.settings().labels.virtual_unread_counts;
                    let f = self.service.store().saved_search(*id);
                    if let Ok(f) = f {
                        row.set_child(Some(&virtual_content(&self.service, &f, counts)));
                    }
                }
                Some(Entry::Label(_)) | None => {}
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Action {
    Archive,
    /// `true`: es spam; `false`: no lo es.
    Spam(bool),
    Delete,
    Move(i64),
    ToggleSeen,
    ToggleFlag,
    ToggleLabel(i64),
    ClearLabels,
}

const UNIFIED_TITLE: &str = "Todas las bandejas";

fn unified_row(service: &Service) -> gtk::ListBoxRow {
    gtk::ListBoxRow::builder().child(&unified_content(service)).build()
}

fn unified_content(service: &Service) -> gtk::Box {
    let unread = service.store().unread_by_role(FolderRole::Inbox).unwrap_or(0);
    sidebar_content("mail-send-receive-symbolic", UNIFIED_TITLE, unread)
}

/// Cabecera no seleccionable (email de la cuenta, «Etiquetas»…).
fn section_header(text: &str) -> gtk::ListBoxRow {
    let label = gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .margin_top(12)
        .css_classes(["heading", "dim-label"])
        .build();
    gtk::ListBoxRow::builder().child(&label).selectable(false).activatable(false).build()
}

fn folder_row(f: &Folder) -> gtk::ListBoxRow {
    gtk::ListBoxRow::builder().child(&folder_content(f)).build()
}

fn folder_content(f: &Folder) -> gtk::Box {
    let icon = match f.role {
        Some(FolderRole::Inbox) => "mail-unread-symbolic",
        Some(FolderRole::Sent) => "mail-send-symbolic",
        Some(FolderRole::Drafts) => "document-edit-symbolic",
        Some(FolderRole::Trash) => "user-trash-symbolic",
        Some(FolderRole::Junk) => "mail-mark-junk-symbolic",
        Some(FolderRole::Archive) => "folder-download-symbolic",
        None => "folder-symbolic",
    };
    sidebar_content(icon, &display_name(f), f.unread_count)
}

fn label_content(l: &Label) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    b.append(&crate::labels::dot(&l.color));
    b.append(
        &gtk::Label::builder()
            .label(&l.name)
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build(),
    );
    b
}

fn virtual_content(service: &Service, f: &rustlook_core::SavedSearch, counts: bool) -> gtk::Box {
    let unread = if counts { service.store().count_unread(&f.criteria).unwrap_or(0) } else { 0 };
    sidebar_content("folder-saved-search-symbolic", &f.name, unread)
}

fn sidebar_content(icon: &str, name: &str, unread: i64) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    b.append(&gtk::Image::from_icon_name(icon));
    b.append(
        &gtk::Label::builder()
            .label(name)
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build(),
    );
    if unread > 0 {
        b.append(
            &gtk::Label::builder()
                .label(unread.to_string())
                .css_classes(["dim-label", "numeric"])
                .build(),
        );
    }
    b
}

/// Nombre en español para las carpetas especiales; el del servidor para el resto.
fn display_name(f: &Folder) -> String {
    match f.role {
        Some(FolderRole::Inbox) => "Bandeja de entrada".into(),
        Some(FolderRole::Sent) => "Enviados".into(),
        Some(FolderRole::Drafts) => "Borradores".into(),
        Some(FolderRole::Trash) => "Papelera".into(),
        Some(FolderRole::Junk) => "Correo no deseado".into(),
        Some(FolderRole::Archive) => "Archivo".into(),
        _ => f.name.clone(),
    }
}

fn message_row(m: &MessageSummary, labels: &[Label]) -> gtk::ListBoxRow {
    let sender = m
        .from
        .as_ref()
        .map(|a| a.name.clone().unwrap_or_else(|| a.email.clone()))
        .unwrap_or_else(|| "(sin remitente)".into());
    let date = m.date.with_timezone(&chrono::Local);
    let today = chrono::Local::now().date_naive();
    let date = if date.date_naive() == today {
        date.format("%H:%M").to_string()
    } else {
        date.format("%d/%m/%Y").to_string()
    };

    let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    top.append(&label(&sender, true, &["heading"]));
    if m.has_attachments {
        top.append(&gtk::Image::from_icon_name("mail-attachment-symbolic"));
    }
    top.append(&gtk::Label::builder().label(date).css_classes(["dim-label", "caption"]).build());
    let subject = if m.subject.is_empty() { "(sin asunto)" } else { &m.subject };
    let b = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .margin_top(6)
        .margin_bottom(6)
        .build();
    b.append(&top);
    b.append(&label(subject, false, &[]));
    b.append(&label(&m.snippet, false, &["dim-label", "caption"]));
    if let Some(chips) = crate::labels::chips(labels, &m.labels, true) {
        b.append(&chips);
    }
    set_bold(b.upcast_ref(), !m.flags.seen);
    gtk::ListBoxRow::builder().child(&b).build()
}

fn label(text: &str, expand: bool, classes: &[&str]) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .hexpand(expand)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(classes.iter().map(|s| s.to_string()).collect::<Vec<_>>())
        .build()
}

/// Negrita en asunto para los no leídos (el remitente ya va en "heading").
fn set_bold(w: &gtk::Widget, bold: bool) {
    if let Some(subject) = w.first_child().and_then(|t| t.next_sibling()) {
        let attrs = gtk::pango::AttrList::new();
        if bold {
            attrs.insert(gtk::pango::AttrInt::new_weight(gtk::pango::Weight::Bold));
        }
        if let Ok(l) = subject.downcast::<gtk::Label>() {
            l.set_attributes(Some(&attrs));
        }
    }
}

fn scrolled(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder()
        .child(child)
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build()
}

fn toolbar(header: &adw::HeaderBar, content: &impl IsA<gtk::Widget>) -> gtk::Widget {
    let view = adw::ToolbarView::new();
    view.add_top_bar(header);
    view.set_content(Some(content));
    view.upcast()
}
