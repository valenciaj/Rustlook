// SPDX-License-Identifier: GPL-3.0-or-later
//! Appearance: light/dark/system theme, density and font.
//!
//! Applied at startup and right away from Preferences → Appearance.

use crate::icons::RowIcon;
use adw::prelude::*;
use rustlook_core::config::{AppearanceConfig, Config, Density, Theme};
use rustlook_i18n::tr;
use std::cell::{Cell, OnceCell, RefCell};

thread_local! {
    /// Stylesheet for density and plain text (one for the whole app).
    static PROVIDER: OnceCell<gtk::CssProvider> = const { OnceCell::new() };
    /// System font before changing it, to go back to it and scale from it.
    static SYSTEM_FONT: OnceCell<String> = const { OnceCell::new() };
    static DARK_MESSAGES: Cell<bool> = const { Cell::new(true) };
    static CURRENT: RefCell<Option<AppearanceConfig>> = const { RefCell::new(None) };
}

/// CSS class of the body of plain-text messages.
pub const PLAIN_BODY_CLASS: &str = "rustlook-plain-body";

/// Buttons of the window and corners like those of Windows' own applications: the buttons fill the
/// corner of the header bar, and the one to close turns red.
const WINDOWS_CSS: &str = "\
    :root { --window-radius: 8px; }\n\
    windowcontrols.end { margin: -6px -7px -6px 6px; border-spacing: 0; }\n\
    windowcontrols.end > button { min-width: 46px; min-height: 0; margin: 0; padding: 0; \
      border-radius: 0; }\n\
    windowcontrols.end > button > image { background: none; box-shadow: none; }\n\
    windowcontrols.end > button:hover { background: alpha(currentColor, 0.08); }\n\
    windowcontrols.end > button:active { background: alpha(currentColor, 0.14); }\n\
    windowcontrols.end > button.close:hover { background: #c42b1c; color: white; }\n\
    windowcontrols.end > button.close:active { background: #b3271a; color: white; }\n";

/// Applies the theme, density and font to the whole application.
pub fn apply(a: &AppearanceConfig) {
    let same = CURRENT.with(|c| c.borrow().as_ref() == Some(a));
    if same {
        return;
    }
    CURRENT.with(|c| *c.borrow_mut() = Some(a.clone()));
    adw::StyleManager::default().set_color_scheme(color_scheme(a.theme));
    DARK_MESSAGES.with(|d| d.set(a.dark_messages));
    apply_font(&a.font_family, a.font_scale);
    let mut css = css(a.density, a.monospace_plain);
    if cfg!(windows) {
        css.push_str(WINDOWS_CSS);
    }
    css.push_str(crate::link_address::CSS);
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

/// Should message HTML be darkened right now?
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn dark_messages() -> bool {
    DARK_MESSAGES.with(Cell::get) && adw::StyleManager::default().is_dark()
}

/// Changes the interface font (`gtk-font-name`) starting from the system one.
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

/// Pango name of the resulting font (`None`: leave the system one as is).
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

/// CSS for the density and plain text.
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

/// Extra style for the message HTML: inverts the colours in the dark theme (images are
/// inverted again so they look right).
pub fn html_dark_style() -> &'static str {
    "html{filter:invert(1) hue-rotate(180deg);background:#fff}\
     img,video,picture,svg,[style*=\"background-image\"]\
     {filter:invert(1) hue-rotate(180deg)}"
}

/// Settings in Preferences → Appearance.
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
        self.family_row.set_subtitle(if f.is_empty() { tr("System font") } else { f.as_str() });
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

/// Preferences → Appearance page. Changes are visible right away.
pub fn page(dialog: &crate::prefs_dialog::PrefsDialog, c: &Config) -> std::rc::Rc<Prefs> {
    let a = &c.appearance;
    let page = adw::PreferencesPage::builder()
        .name("appearance")
        .title(tr("Appearance"))
        .icon_name("applications-graphics-symbolic")
        .build();
    dialog.add(&page);

    let themes: Vec<&str> = Theme::ALL.iter().map(|t| t.label()).collect();
    let densities: Vec<&str> = Density::ALL.iter().map(|d| d.label()).collect();
    let scale = adw::SpinRow::with_range(75.0, 200.0, 5.0).with_icon("zoom-in-symbolic");
    scale.set_title(tr("Font size"));
    scale.set_subtitle(tr("As a % of the system size"));
    scale.set_value(a.font_scale.into());
    let family_row = adw::ActionRow::builder()
        .title(tr("Interface font"))
        .build()
        .with_icon("preferences-desktop-font-symbolic");
    let prefs = std::rc::Rc::new(Prefs {
        theme: combo(
            tr("Theme"),
            tr("System: follows the desktop's light or dark style"),
            &themes,
            Theme::ALL.iter().position(|t| *t == a.theme).unwrap_or(0),
        )
        .with_icon("preferences-desktop-appearance-symbolic"),
        density: combo(
            tr("Density"),
            tr("Space between rows and buttons"),
            &densities,
            Density::ALL.iter().position(|d| *d == a.density).unwrap_or(1),
        )
        .with_icon("view-continuous-symbolic"),
        family: RefCell::new(a.font_family.clone()),
        family_row,
        scale,
        monospace: adw::SwitchRow::builder()
            .title(tr("Plain text in a fixed-width font"))
            .subtitle(tr("For messages without HTML (text tables, patches…)"))
            .active(a.monospace_plain)
            .build()
            .with_icon("utilities-terminal-symbolic"),
        dark_messages: adw::SwitchRow::builder()
            .title(tr("Darken HTML messages"))
            .subtitle(tr("With the dark theme, inverts the message colours (not the images)"))
            .active(a.dark_messages)
            .build()
            .with_icon("night-light-symbolic"),
    });
    prefs.show_family();

    // Choose a font or go back to the system one.
    let pick = gtk::Button::builder()
        .icon_name("document-edit-symbolic")
        .tooltip_text(tr("Choose font"))
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    let reset = gtk::Button::builder()
        .icon_name("edit-undo-symbolic")
        .tooltip_text(tr("Use the system one"))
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
            let fd = gtk::FontDialog::builder().title(tr("Interface font")).modal(true).build();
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

    let colors = adw::PreferencesGroup::builder().title(tr("Colours")).build();
    colors.add(&prefs.theme);
    colors.add(&prefs.dark_messages);
    page.add(&colors);
    let layout = adw::PreferencesGroup::builder().title(tr("Density")).build();
    layout.add(&prefs.density);
    page.add(&layout);
    let font = adw::PreferencesGroup::builder().title(tr("Font")).build();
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
