// SPDX-License-Identifier: GPL-3.0-or-later
//! Preferencias → Noticias: todos los ajustes de `[feeds]` en config.toml.

use adw::prelude::*;
use rustlook_core::config::{Config, FeedOpen};

pub struct FeedsPrefs {
    update: adw::SpinRow,
    on_start: adw::SwitchRow,
    keep_days: adw::SpinRow,
    keep_unread: adw::SwitchRow,
    max_items: adw::SpinRow,
    open_as: adw::ComboRow,
    images: adw::SwitchRow,
    mark_read: adw::SwitchRow,
    notify: adw::SwitchRow,
}

fn spin(title: &str, subtitle: &str, max: f64, step: f64, value: u32) -> adw::SpinRow {
    let row = adw::SpinRow::with_range(0.0, max, step);
    row.set_title(title);
    row.set_subtitle(subtitle);
    row.set_value(f64::from(value));
    row
}

fn switch(title: &str, subtitle: &str, active: bool) -> adw::SwitchRow {
    adw::SwitchRow::builder().title(title).subtitle(subtitle).active(active).build()
}

pub fn page(dialog: &adw::PreferencesDialog, c: &Config) -> FeedsPrefs {
    let f = &c.feeds;
    let open_as = adw::ComboRow::builder()
        .title("Al abrir una noticia")
        .subtitle("Con W se cambia en cada noticia")
        .model(&gtk::StringList::new(&["Mostrar el resumen", "Mostrar la página web"]))
        .selected(match f.open_as {
            FeedOpen::Summary => 0,
            FeedOpen::WebPage => 1,
        })
        .build();
    let p = FeedsPrefs {
        update: spin(
            "Comprobar cada (minutos)",
            "0: solo con el botón. Cada canal puede tener los suyos en sus propiedades",
            7.0 * 24.0 * 60.0,
            5.0,
            f.update_minutes,
        ),
        on_start: switch("Comprobar al arrancar", "", f.check_on_start),
        keep_days: spin(
            "Guardar las noticias (días)",
            "0: siempre. Las destacadas no se borran nunca",
            3650.0,
            1.0,
            f.keep_days,
        ),
        keep_unread: switch("No borrar las no leídas", "Aunque pasen los días", f.keep_unread),
        max_items: spin(
            "Noticias por canal como mucho",
            "0: sin límite. Las destacadas no cuentan",
            100_000.0,
            50.0,
            f.max_items,
        ),
        open_as,
        images: switch(
            "Cargar imágenes",
            "En el resumen. La web del canal puede saber que lo has leído",
            f.remote_images,
        ),
        mark_read: switch("Marcar como leída al abrir", "", f.mark_read_on_open),
        notify: switch("Avisar de noticias nuevas", "Con la ventana en segundo plano", f.notify),
    };
    let page = adw::PreferencesPage::builder()
        .title("Noticias")
        .icon_name("application-rss+xml-symbolic")
        .build();
    let group = |title: &str, rows: &[&gtk::Widget]| {
        let g = adw::PreferencesGroup::builder().title(title).build();
        for r in rows {
            g.add(*r);
        }
        page.add(&g);
    };
    group("Comprobar", &[p.update.upcast_ref(), p.on_start.upcast_ref(), p.notify.upcast_ref()]);
    group("Lectura", &[p.open_as.upcast_ref(), p.images.upcast_ref(), p.mark_read.upcast_ref()]);
    group(
        "Guardar",
        &[p.keep_days.upcast_ref(), p.keep_unread.upcast_ref(), p.max_items.upcast_ref()],
    );
    let dep = p.keep_unread.clone();
    dep.set_sensitive(f.keep_days > 0);
    p.keep_days.connect_value_notify(move |s| dep.set_sensitive(s.value() > 0.0));
    dialog.add(&page);
    p
}

impl FeedsPrefs {
    pub fn apply(&self, c: &mut Config) {
        let n = |s: &adw::SpinRow| s.value() as u32;
        let f = &mut c.feeds;
        f.update_minutes = n(&self.update);
        f.check_on_start = self.on_start.is_active();
        f.keep_days = n(&self.keep_days);
        f.keep_unread = self.keep_unread.is_active();
        f.max_items = n(&self.max_items);
        f.open_as =
            if self.open_as.selected() == 1 { FeedOpen::WebPage } else { FeedOpen::Summary };
        f.remote_images = self.images.is_active();
        f.mark_read_on_open = self.mark_read.is_active();
        f.notify = self.notify.is_active();
    }
}
