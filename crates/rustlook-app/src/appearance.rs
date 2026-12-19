// SPDX-License-Identifier: GPL-3.0-or-later
//! Apariencia: tema claro/oscuro/del sistema, densidad y letra.
//!
//! Se aplica al arrancar y al momento desde Preferencias → Apariencia.

use adw::prelude::*;
use rustlook_core::config::{AppearanceConfig, Config, Density, Theme};
use std::cell::{Cell, OnceCell, RefCell};

thread_local! {
    /// Hoja de estilo de la densidad y el texto plano (una para toda la app).
    static PROVIDER: OnceCell<gtk::CssProvider> = const { OnceCell::new() };
    /// Letra del sistema antes de cambiarla, para volver a ella y escalar desde ella.
    static SYSTEM_FONT: OnceCell<String> = const { OnceCell::new() };
    static DARK_MESSAGES: Cell<bool> = const { Cell::new(true) };
    static CURRENT: RefCell<Option<AppearanceConfig>> = const { RefCell::new(None) };
}

/// Clase CSS del cuerpo de los mensajes de texto plano.
pub const PLAIN_BODY_CLASS: &str = "rustlook-plain-body";

/// Aplica el tema, la densidad y la letra a toda la aplicación.
pub fn apply(a: &AppearanceConfig) {
    let same = CURRENT.with(|c| c.borrow().as_ref() == Some(a));
    if same {
        return;
    }
    CURRENT.with(|c| *c.borrow_mut() = Some(a.clone()));
    adw::StyleManager::default().set_color_scheme(color_scheme(a.theme));
    DARK_MESSAGES.with(|d| d.set(a.dark_messages));
    apply_font(&a.font_family, a.font_scale);
    let css = css(a.density, a.monospace_plain);
    PROVIDER.with(|p| {
        let provider = p.get_or_init(|| {
            let provider = gtk::CssProvider::new();
            if let Some(display) = gtk::gdk::Display::default() {
                gtk::style_context_add_provider_for_display(
                    &display,
                    &provider,
                    gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
                );
            }
            provider
        });
        provider.load_from_string(&css);
    });
}

fn color_scheme(t: Theme) -> adw::ColorScheme {
    match t {
        Theme::System => adw::ColorScheme::Default,
        Theme::Light => adw::ColorScheme::ForceLight,
        Theme::Dark => adw::ColorScheme::ForceDark,
    }
}

/// ¿Hay que oscurecer el HTML de los mensajes ahora mismo?
pub fn dark_messages() -> bool {
    DARK_MESSAGES.with(Cell::get) && adw::StyleManager::default().is_dark()
}

/// Cambia la letra de la interfaz (`gtk-font-name`) partiendo de la del sistema.
fn apply_font(family: &str, scale: u32) {
    let Some(settings) = gtk::Settings::default() else { return };
    let system = SYSTEM_FONT.with(|s| {
        s.get_or_init(|| settings.gtk_font_name().map(|f| f.to_string()).unwrap_or_default())
            .clone()
    });
    if let Some(name) = font_name(&system, family, scale) {
        settings.set_gtk_font_name(Some(&name));
    }
}

/// Nombre Pango de la letra resultante (`None`: dejar la del sistema tal cual).
fn font_name(system: &str, family: &str, scale: u32) -> Option<String> {
    if family.trim().is_empty() && scale == 100 {
        return (!system.is_empty()).then(|| system.to_string());
    }
    let mut desc = gtk::pango::FontDescription::from_string(if system.is_empty() {
        "Sans 11"
    } else {
        system
    });
    if !family.trim().is_empty() {
        desc.set_family(family.trim());
    }
    let size = if desc.size() > 0 { desc.size() } else { 11 * gtk::pango::SCALE };
    desc.set_size(size * scale as i32 / 100);
    Some(desc.to_string())
}

/// CSS de la densidad y del texto plano.
fn css(density: Density, monospace_plain: bool) -> String {
    let mut css = String::new();
    match density {
        Density::Normal => {}
        Density::Compact => css.push_str(
            "row { min-height: 0; }\n\
             .navigation-sidebar > row { padding-top: 2px; padding-bottom: 2px; \
               margin-top: 0; margin-bottom: 0; }\n\
             row.activatable, .boxed-list > row { min-height: 40px; }\n\
             headerbar { min-height: 38px; }\n\
             button { min-height: 20px; padding: 2px 8px; }\n\
             button.image-button { padding: 2px; }\n",
        ),
        Density::Touch => css.push_str(
            ".navigation-sidebar > row { padding-top: 10px; padding-bottom: 10px; }\n\
             headerbar { min-height: 54px; }\n\
             button { min-height: 32px; padding: 6px 14px; }\n\
             button.image-button { padding: 8px; }\n",
        ),
    }
    if monospace_plain {
        css.push_str(&format!(".{PLAIN_BODY_CLASS} {{ font-family: monospace; }}\n"));
    }
    css
}

/// Estilo extra para el HTML del mensaje: invierte los colores en tema oscuro
/// (las imágenes se vuelven a invertir para que se vean bien).
pub fn html_dark_style() -> &'static str {
    "html{filter:invert(1) hue-rotate(180deg);background:#fff}\
     img,video,picture,svg,[style*=\"background-image\"]\
     {filter:invert(1) hue-rotate(180deg)}"
}

/// Ajustes de Preferencias → Apariencia.
pub struct Prefs {
    theme: adw::ComboRow,
    density: adw::ComboRow,
    family: RefCell<String>,
    family_row: adw::ActionRow,
    scale: adw::SpinRow,
    monospace: adw::SwitchRow,
    dark_messages: adw::SwitchRow,
}

impl Prefs {
    pub fn apply(&self, c: &mut Config) {
        c.appearance = self.read();
    }

    fn read(&self) -> AppearanceConfig {
        AppearanceConfig {
            theme: Theme::ALL.get(self.theme.selected() as usize).copied().unwrap_or_default(),
            density: Density::ALL
                .get(self.density.selected() as usize)
                .copied()
                .unwrap_or_default(),
            font_family: self.family.borrow().clone(),
            font_scale: self.scale.value() as u32,
            monospace_plain: self.monospace.is_active(),
            dark_messages: self.dark_messages.is_active(),
        }
    }

    fn show_family(&self) {
        let f = self.family.borrow();
        self.family_row.set_subtitle(if f.is_empty() { "La del sistema" } else { f.as_str() });
    }
}

fn combo(title: &str, subtitle: &str, names: &[&str], selected: usize) -> adw::ComboRow {
    let row = adw::ComboRow::builder()
        .title(title)
        .subtitle(subtitle)
        .model(&gtk::StringList::new(names))
        .build();
    row.set_selected(selected as u32);
    row
}

/// Página Preferencias → Apariencia. Los cambios se ven al momento.
pub fn page(dialog: &adw::PreferencesDialog, c: &Config) -> std::rc::Rc<Prefs> {
    let a = &c.appearance;
    let page = adw::PreferencesPage::builder()
        .title("Apariencia")
        .icon_name("applications-graphics-symbolic")
        .build();
    dialog.add(&page);

    let themes: Vec<&str> = Theme::ALL.iter().map(|t| t.label()).collect();
    let densities: Vec<&str> = Density::ALL.iter().map(|d| d.label()).collect();
    let scale = adw::SpinRow::with_range(75.0, 200.0, 5.0);
    scale.set_title("Tamaño de la letra");
    scale.set_subtitle("En % del tamaño del sistema");
    scale.set_value(a.font_scale.into());
    let family_row = adw::ActionRow::builder().title("Letra de la interfaz").build();
    let prefs = std::rc::Rc::new(Prefs {
        theme: combo(
            "Tema",
            "Del sistema: sigue el estilo claro u oscuro del escritorio",
            &themes,
            Theme::ALL.iter().position(|t| *t == a.theme).unwrap_or(0),
        ),
        density: combo(
            "Densidad",
            "Espacio entre filas y botones",
            &densities,
            Density::ALL.iter().position(|d| *d == a.density).unwrap_or(1),
        ),
        family: RefCell::new(a.font_family.clone()),
        family_row,
        scale,
        monospace: adw::SwitchRow::builder()
            .title("Texto plano con letra de ancho fijo")
            .subtitle("Para mensajes sin HTML (tablas en texto, parches…)")
            .active(a.monospace_plain)
            .build(),
        dark_messages: adw::SwitchRow::builder()
            .title("Oscurecer los mensajes HTML")
            .subtitle("Con el tema oscuro, invierte los colores del mensaje (no las imágenes)")
            .active(a.dark_messages)
            .build(),
    });
    prefs.show_family();

    // Elegir letra o volver a la del sistema.
    let pick = gtk::Button::builder()
        .icon_name("document-edit-symbolic")
        .tooltip_text("Elegir letra")
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    let reset = gtk::Button::builder()
        .icon_name("edit-undo-symbolic")
        .tooltip_text("Usar la del sistema")
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    prefs.family_row.add_suffix(&pick);
    prefs.family_row.add_suffix(&reset);

    let live = {
        let p = prefs.clone();
        move || apply(&p.read())
    };
    {
        let (p, f, d) = (prefs.clone(), live.clone(), dialog.clone());
        pick.connect_clicked(move |_| {
            let fd = gtk::FontDialog::builder().title("Letra de la interfaz").modal(true).build();
            let root = d.root().and_then(|r| r.downcast::<gtk::Window>().ok());
            let (p, f) = (p.clone(), f.clone());
            fd.choose_family(
                root.as_ref(),
                None::<&gtk::pango::FontFamily>,
                None::<&gtk::gio::Cancellable>,
                move |res| {
                    if let Ok(fam) = res {
                        *p.family.borrow_mut() = fam.name().to_string();
                        p.show_family();
                        f();
                    }
                },
            );
        });
    }
    {
        let (p, f) = (prefs.clone(), live.clone());
        reset.connect_clicked(move |_| {
            p.family.borrow_mut().clear();
            p.show_family();
            f();
        });
    }
    let f = live.clone();
    prefs.theme.connect_selected_notify(move |_| f());
    let f = live.clone();
    prefs.density.connect_selected_notify(move |_| f());
    let f = live.clone();
    prefs.scale.connect_value_notify(move |_| f());
    let f = live.clone();
    prefs.monospace.connect_active_notify(move |_| f());
    let f = live;
    prefs.dark_messages.connect_active_notify(move |_| f());

    let colors = adw::PreferencesGroup::builder().title("Colores").build();
    colors.add(&prefs.theme);
    colors.add(&prefs.dark_messages);
    page.add(&colors);
    let layout = adw::PreferencesGroup::builder().title("Densidad").build();
    layout.add(&prefs.density);
    page.add(&layout);
    let font = adw::PreferencesGroup::builder().title("Letra").build();
    font.add(&prefs.family_row);
    font.add(&prefs.scale);
    font.add(&prefs.monospace);
    page.add(&font);
    prefs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_from_system() {
        assert_eq!(font_name("Cantarell 11", "", 100).as_deref(), Some("Cantarell 11"));
        assert_eq!(font_name("Cantarell 10", "", 120).as_deref(), Some("Cantarell 12"));
        assert_eq!(font_name("Cantarell 11", "Noto Sans", 100).as_deref(), Some("Noto Sans 11"));
        assert_eq!(font_name("", "", 100), None);
    }

    #[test]
    fn density_css() {
        assert!(css(Density::Normal, false).is_empty());
        assert!(css(Density::Compact, false).contains("padding-top: 2px"));
        assert!(css(Density::Touch, true).contains(PLAIN_BODY_CLASS));
    }
}
