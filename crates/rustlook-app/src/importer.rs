// SPDX-License-Identifier: GPL-3.0-or-later
//! Preferencias → Importar: traer el correo de Thunderbird (perfiles, mbox),
//! carpetas Maildir y ficheros PST de Outlook a una cuenta.

use crate::run_bg;
use adw::prelude::*;
use gtk::{gio, glib};
use rustlook_core::config::Config;
use rustlook_service::Service;
use rustlook_service::import::{ImportProgress, SourceKind};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

/// Nombre de la página, para abrirla desde el menú principal.
pub const PAGE_NAME: &str = "importar";

/// Ajustes de Preferencias → Importar.
#[derive(Clone)]
pub struct Prefs {
    root: adw::EntryRow,
    skip_duplicates: adw::SwitchRow,
    keep_flags: adw::SwitchRow,
    skip_deleted: adw::SwitchRow,
    readpst: adw::EntryRow,
}

impl Prefs {
    pub fn apply(&self, c: &mut Config) {
        c.import.root_folder = self.root.text().trim().to_string();
        c.import.skip_duplicates = self.skip_duplicates.is_active();
        c.import.keep_flags = self.keep_flags.is_active();
        c.import.skip_deleted = self.skip_deleted.is_active();
        c.import.readpst = self.readpst.text().trim().to_string();
    }
}

/// ¿Está instalado el conversor de PST?
fn readpst_available(cmd: &str) -> bool {
    std::process::Command::new(cmd)
        .arg("-V")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok()
}

fn kind_name(kind: SourceKind) -> &'static str {
    match kind {
        SourceKind::Mbox => "mbox",
        SourceKind::Thunderbird => "perfil de Thunderbird",
        SourceKind::Pst => "PST de Outlook",
    }
}

pub fn page(dialog: &adw::PreferencesDialog, service: &Arc<Service>, c: &Config) -> Prefs {
    let page = adw::PreferencesPage::builder()
        .name(PAGE_NAME)
        .title("Importar")
        .icon_name("document-open-symbolic")
        .build();
    dialog.add(&page);
    let i = &c.import;
    let switch = |title: &str, subtitle: &str, on: bool| {
        adw::SwitchRow::builder().title(title).subtitle(subtitle).active(on).build()
    };
    let prefs = Prefs {
        root: adw::EntryRow::builder()
            .title("Carpeta donde se importa (vacío: en la raíz de la cuenta)")
            .text(&i.root_folder)
            .build(),
        skip_duplicates: switch(
            "Saltar los que ya están",
            "Mismo Message-ID en la cuenta: así se puede repetir sin duplicar",
            i.skip_duplicates,
        ),
        keep_flags: switch(
            "Conservar leído, destacado y etiquetas",
            "También respondido y las etiquetas de colores de Thunderbird",
            i.keep_flags,
        ),
        skip_deleted: switch(
            "Saltar los borrados sin compactar",
            "Thunderbird guarda los borrados hasta compactar la carpeta",
            i.skip_deleted,
        ),
        readpst: adw::EntryRow::builder()
            .title("Conversor de PST (readpst, paquete pst-utils)")
            .text(&i.readpst)
            .build(),
    };

    // ---------- Orígenes ----------
    let sources = adw::PreferencesGroup::builder()
        .title("Importar correo")
        .description(
            "Los mensajes se suben a la cuenta que elijas, con sus carpetas: quedan en el \
             servidor y en tus otros equipos. Cierra Thunderbird antes de importar su perfil.",
        )
        .build();
    let start = {
        let (dialog, service, prefs) = (dialog.clone(), service.clone(), prefs.clone());
        Rc::new(move |kind: SourceKind, path: PathBuf| {
            // Lo que haya en esta página vale ya para esta importación.
            let mut c = service.settings();
            prefs.apply(&mut c);
            service.set_settings(&c);
            wizard(&dialog, &service, kind, path);
        })
    };
    let button =
        |label: &str| gtk::Button::builder().label(label).valign(gtk::Align::Center).build();
    for p in service.thunderbird_profiles() {
        let row = adw::ActionRow::builder()
            .title(format!("Thunderbird: {}", p.name))
            .subtitle(p.path.display().to_string())
            .build();
        if p.default {
            row.set_title(&format!("Thunderbird: {} (predeterminado)", p.name));
        }
        let b = button("Importar…");
        let (start, path) = (start.clone(), p.path.clone());
        b.connect_clicked(move |_| start(SourceKind::Thunderbird, path.clone()));
        row.add_suffix(&b);
        sources.add(&row);
    }
    let pick =
        |title: &str, subtitle: &str, kind: SourceKind, folder: bool, filter: Option<&str>| {
            let row = adw::ActionRow::builder().title(title).subtitle(subtitle).build();
            let b = button(if folder { "Elegir carpeta…" } else { "Elegir fichero…" });
            let start = start.clone();
            let filter = filter.map(str::to_string);
            let picker_title = title.to_string();
            b.connect_clicked(move |b| {
                let fd = gtk::FileDialog::builder().title(picker_title.as_str()).build();
                if let Some(pattern) = &filter {
                    let f = gtk::FileFilter::new();
                    for p in pattern.split(';') {
                        f.add_pattern(p);
                    }
                    f.set_name(Some(pattern));
                    let list = gio::ListStore::new::<gtk::FileFilter>();
                    list.append(&f);
                    fd.set_filters(Some(&list));
                }
                let root = b.root().and_then(|r| r.downcast::<gtk::Window>().ok());
                let start = start.clone();
                let done = move |res: Result<gio::File, glib::Error>| {
                    if let Some(path) = res.ok().and_then(|f| f.path()) {
                        start(kind, path);
                    }
                };
                if folder {
                    fd.select_folder(root.as_ref(), gio::Cancellable::NONE, done);
                } else {
                    fd.open(root.as_ref(), gio::Cancellable::NONE, done);
                }
            });
            row.add_suffix(&b);
            row
        };
    sources.add(&pick(
        "Otro perfil de Thunderbird",
        "La carpeta del perfil (la que tiene Mail/ e ImapMail/)",
        SourceKind::Thunderbird,
        true,
        None,
    ));
    sources.add(&pick(
        "Fichero mbox",
        "Thunderbird, Evolution, mutt, Google Takeout…",
        SourceKind::Mbox,
        false,
        None,
    ));
    sources.add(&pick(
        "Carpeta con mbox o Maildir",
        "Importa todos los que haya dentro, con sus subcarpetas",
        SourceKind::Mbox,
        true,
        None,
    ));
    let pst_subtitle = if readpst_available(&i.readpst) {
        "Outlook para Windows: fichero .pst u .ost"
    } else {
        "Hace falta readpst: sudo apt install pst-utils"
    };
    sources.add(&pick(
        "Fichero PST de Outlook",
        pst_subtitle,
        SourceKind::Pst,
        false,
        Some("*.pst;*.PST;*.ost;*.OST"),
    ));
    page.add(&sources);

    // ---------- Ajustes ----------
    let settings = adw::PreferencesGroup::builder().title("Ajustes").build();
    settings.add(&prefs.root);
    settings.add(&prefs.skip_duplicates);
    settings.add(&prefs.keep_flags);
    settings.add(&prefs.skip_deleted);
    settings.add(&prefs.readpst);
    page.add(&settings);
    prefs
}

/// Diálogo de importación: cuenta de destino, carpetas y progreso.
fn wizard(
    parent: &adw::PreferencesDialog,
    service: &Arc<Service>,
    kind: SourceKind,
    path: PathBuf,
) {
    let accounts = service.store().accounts().unwrap_or_default();
    if accounts.is_empty() {
        parent.add_toast(adw::Toast::new("Primero añade una cuenta (Cuentas)"));
        return;
    }
    let dialog = adw::Dialog::builder()
        .title("Importar correo")
        .content_width(560)
        .content_height(520)
        .build();
    let header = adw::HeaderBar::new();
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);

    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .margin_top(12)
        .margin_bottom(18)
        .margin_start(18)
        .margin_end(18)
        .build();
    let source = adw::PreferencesGroup::builder()
        .title(format!("Origen: {}", kind_name(kind)))
        .description(path.display().to_string())
        .build();
    let names: Vec<String> =
        accounts.iter().map(|a| format!("{} <{}>", a.display_name, a.email)).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let account = adw::ComboRow::builder()
        .title("Cuenta de destino")
        .model(&gtk::StringList::new(&names))
        .build();
    source.add(&account);
    content.append(&source);
    // Progreso y resultado arriba, para que se vean sin desplazarse.
    let progress = gtk::ProgressBar::builder().show_text(true).visible(false).build();
    content.append(&progress);
    let result = gtk::Label::builder().wrap(true).xalign(0.0).visible(false).build();
    content.append(&result);

    let folders = gtk::ListBox::builder().css_classes(["boxed-list"]).build();
    folders.set_selection_mode(gtk::SelectionMode::None);
    let folders_title =
        gtk::Label::builder().label("Carpetas").xalign(0.0).css_classes(["heading"]).build();
    content.append(&folders_title);
    content.append(&folders);

    let scroll = gtk::ScrolledWindow::builder()
        .child(&content)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .build();
    view.set_content(Some(&scroll));

    let go = gtk::Button::builder().label("Importar").css_classes(["suggested-action"]).build();
    let bottom = gtk::Box::builder()
        .halign(gtk::Align::End)
        .margin_top(6)
        .margin_bottom(12)
        .margin_end(18)
        .build();
    bottom.append(&go);
    view.add_bottom_bar(&bottom);
    dialog.set_child(Some(&view));

    // Carpetas que se crearán (para PST haría falta convertirlo dos veces: se omite).
    let root = service.settings().import.root_folder;
    if kind == SourceKind::Pst {
        let where_ =
            if root.is_empty() { "la raíz de la cuenta".into() } else { format!("«{root}»") };
        folders.append(
            &adw::ActionRow::builder().title(format!("Las del PST, bajo {where_}")).build(),
        );
    } else {
        let spinner = adw::ActionRow::builder().title("Buscando carpetas…").build();
        folders.append(&spinner);
        let (svc, folders, go, path) = (service.clone(), folders.clone(), go.clone(), path.clone());
        glib::spawn_future_local(async move {
            let r = run_bg(async move { svc.import_plan(kind, &path).await }).await;
            folders.remove_all();
            match r {
                Ok(plan) if plan.is_empty() => {
                    folders.append(&adw::ActionRow::builder().title("No hay correo aquí").build());
                    go.set_sensitive(false);
                }
                Ok(plan) => {
                    for p in plan {
                        let row = adw::ActionRow::builder()
                            .title(glib::markup_escape_text(&p.source))
                            .subtitle(glib::markup_escape_text(&format!("→ {}", p.target)))
                            .build();
                        folders.append(&row);
                    }
                }
                Err(e) => {
                    let row = adw::ActionRow::builder()
                        .title("No se puede importar")
                        .subtitle(glib::markup_escape_text(&e.to_string()))
                        .build();
                    folders.append(&row);
                    go.set_sensitive(false);
                }
            }
        });
    }

    let running = Rc::new(RefCell::new(false));
    {
        let running = running.clone();
        dialog.connect_close_attempt(move |d| {
            if !*running.borrow() {
                d.force_close();
            }
        });
        dialog.set_can_close(false);
    }
    {
        let (svc, dialog, parent) = (service.clone(), dialog.clone(), parent.clone());
        go.connect_clicked(move |go| {
            if go.label().as_deref() == Some("Cerrar") {
                dialog.force_close();
                return;
            }
            let Some(acc) = accounts.get(account.selected() as usize) else { return };
            let account_id = acc.id;
            *running.borrow_mut() = true;
            go.set_sensitive(false);
            account.set_sensitive(false);
            progress.set_visible(true);
            progress.set_text(Some(if kind == SourceKind::Pst {
                "Convirtiendo el PST…"
            } else {
                "Empezando…"
            }));
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<ImportProgress>();
            {
                let progress = progress.clone();
                glib::spawn_future_local(async move {
                    while let Some(p) = rx.recv().await {
                        if p.folder.is_empty() {
                            progress.set_fraction(1.0);
                            progress.set_text(Some(&format!(
                                "Sincronizando… ({} mensajes leídos)",
                                p.messages
                            )));
                            continue;
                        }
                        progress.set_fraction(
                            (p.folder_index.saturating_sub(1)) as f64
                                / p.folder_count.max(1) as f64,
                        );
                        progress.set_text(Some(&format!(
                            "Carpeta {} de {}: {} · {} mensajes",
                            p.folder_index, p.folder_count, p.folder, p.messages
                        )));
                    }
                });
            }
            let (svc, path) = (svc.clone(), path.clone());
            let (go, progress, result, running, parent) =
                (go.clone(), progress.clone(), result.clone(), running.clone(), parent.clone());
            glib::spawn_future_local(async move {
                let r = run_bg(async move {
                    let send = move |p: ImportProgress| {
                        let _ = tx.send(p);
                    };
                    svc.import_mail(account_id, kind, &path, &send).await
                })
                .await;
                *running.borrow_mut() = false;
                progress.set_visible(false);
                result.set_visible(true);
                match r {
                    Ok(rep) => {
                        let mut text = format!(
                            "Importados {} mensajes en {} carpetas.",
                            rep.imported, rep.folders
                        );
                        if rep.duplicates > 0 {
                            text.push_str(&format!(" {} ya estaban.", rep.duplicates));
                        }
                        if rep.deleted > 0 {
                            text.push_str(&format!(" {} borrados sin importar.", rep.deleted));
                        }
                        if rep.failed > 0 {
                            text.push_str(&format!(" {} no se pudieron subir.", rep.failed));
                        }
                        for f in &rep.skipped_folders {
                            text.push_str(&format!("\nCarpeta a medias: {f}"));
                        }
                        if !rep.skipped_folders.is_empty() {
                            result.add_css_class("warning");
                        }
                        result.set_label(&text);
                        parent.add_toast(adw::Toast::new(&format!(
                            "Importados {} mensajes",
                            rep.imported
                        )));
                        crate::labels::refresh_mail();
                    }
                    Err(e) => {
                        result.set_label(&format!("No se pudo importar: {e}"));
                        result.add_css_class("error");
                    }
                }
                go.set_label("Cerrar");
                go.remove_css_class("suggested-action");
                go.set_sensitive(true);
            });
        });
    }
    dialog.present(Some(parent));
}
