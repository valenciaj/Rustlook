// SPDX-License-Identifier: GPL-3.0-or-later
//! Preferences → Translation: every setting of `[translation]` in config.toml, and the API keys
//! (in the keyring).

use crate::icons::RowIcon;
use crate::run_bg;
use adw::prelude::*;
use gtk::glib;
use rustlook_core::config::{Config, TranslationConfig, TranslationView};
use rustlook_i18n::{tr, trf};
use rustlook_service::Service;
use rustlook_service::translate::Provider;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

#[derive(Clone)]
pub struct TranslationPrefs {
    service: Arc<Service>,
    enabled: adw::SwitchRow,
    jev: adw::PasswordEntryRow,
    openai: adw::PasswordEntryRow,
    view: adw::ComboRow,
    models: Models,
}

/// The models to choose from, with a mark on the one in use.
#[derive(Clone)]
struct Models {
    list: gtk::ListBox,
    /// Names in order, and the chosen one.
    names: Rc<RefCell<(Vec<String>, String)>>,
}

impl Models {
    fn draw(&self) {
        self.list.remove_all();
        let (names, chosen) = self.names.borrow().clone();
        let mut first: Option<gtk::CheckButton> = None;
        for name in &names {
            let check = gtk::CheckButton::builder().valign(gtk::Align::Center).build();
            check.set_group(first.as_ref());
            check.set_active(*name == chosen);
            first.get_or_insert_with(|| check.clone());
            let row = adw::ActionRow::builder()
                .use_markup(false)
                .title(name.as_str())
                .activatable_widget(&check)
                .build();
            row.add_prefix(&check);
            let remove = gtk::Button::builder()
                .icon_name("user-trash-symbolic")
                .tooltip_text(tr("Remove from the list"))
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .sensitive(names.len() > 1)
                .build();
            row.add_suffix(&remove);
            let (m, n) = (self.clone(), name.clone());
            check.connect_toggled(move |c| {
                if c.is_active() {
                    m.names.borrow_mut().1 = n.clone();
                }
            });
            let (m, n) = (self.clone(), name.clone());
            remove.connect_clicked(move |_| {
                {
                    let mut names = m.names.borrow_mut();
                    names.0.retain(|x| *x != n);
                    if names.1 == n {
                        names.1 = names.0.first().cloned().unwrap_or_default();
                    }
                }
                // Afterwards: it removes the button that is being pressed.
                let m = m.clone();
                glib::idle_add_local_once(move || m.draw());
            });
            self.list.append(&row);
        }
    }

    /// Adds a model, if it was not there, and chooses it.
    fn add(&self, name: &str) {
        {
            let mut names = self.names.borrow_mut();
            if !names.0.iter().any(|n| n == name) {
                names.0.push(name.into());
            }
            names.1 = name.into();
        }
        self.draw();
    }
}

impl TranslationPrefs {
    pub fn build(
        dialog: &crate::prefs_dialog::PrefsDialog,
        service: &Arc<Service>,
        c: &Config,
    ) -> Self {
        let t = &c.translation;
        let password = |title: &str| {
            adw::PasswordEntryRow::builder()
                .title(title)
                .build()
                .with_icon("dialog-password-symbolic")
        };
        let labels: Vec<&str> = TranslationView::ALL.iter().map(|v| v.label()).collect();
        let list = gtk::ListBox::builder()
            .css_classes(["boxed-list"])
            .selection_mode(gtk::SelectionMode::None)
            .build();
        let p = Self {
            service: service.clone(),
            enabled: adw::SwitchRow::builder()
                .title(tr("Detect the language with Jev"))
                .subtitle(tr(
                    "If a message is not in the language of Rustlook, it offers to translate it",
                ))
                .active(t.enabled)
                .build()
                .with_icon("preferences-desktop-locale-symbolic"),
            jev: password(tr("TypeSafe API key (Jev)")),
            openai: password(tr("OpenAI API key")),
            view:
                adw::ComboRow::builder()
                    .title(tr("Show the translation"))
                    .model(&gtk::StringList::new(&labels))
                    .selected(
                        TranslationView::ALL.iter().position(|v| *v == t.view).unwrap_or(0) as u32
                    )
                    .build()
                    .with_icon("view-dual-symbolic"),
            models: Models {
                list,
                names: Rc::new(RefCell::new((t.models.clone(), t.model.clone()))),
            },
        };

        let page = adw::PreferencesPage::builder()
            .title(tr("Translation"))
            .name("translation")
            .icon_name("preferences-desktop-locale-symbolic")
            .build();
        dialog.add(&page);
        let group = |title: &str, description: &str| {
            let g = adw::PreferencesGroup::builder().title(title).description(description).build();
            page.add(&g);
            g
        };
        let main = group(
            tr("Translation"),
            tr("Jev (TypeSafe) receives the beginning of each message you open, to tell its \
                language. OpenAI receives the whole text, but only when you press Translate. \
                Encrypted messages are never sent."),
        );
        main.add(&p.enabled);
        main.add(&p.view);
        let keys = group(
            tr("API keys"),
            tr("Yours, from each service, which charges you for the use. They are stored in the \
                keyring."),
        );
        keys.add(&p.jev);
        keys.add(&p.openai);
        keys.add(&p.test_row());
        let models = group(
            tr("OpenAI models"),
            tr("The marked one is used by the Translate button; the others are in its menu."),
        );
        models.add(&p.models.list);
        p.models.draw();
        let add = adw::EntryRow::builder()
            .title(tr("Add another model (its name in the OpenAI API)"))
            .show_apply_button(true)
            .build()
            .with_icon("list-add-symbolic");
        let m = p.models.clone();
        add.connect_apply(move |row| {
            let name = row.text().trim().to_string();
            if !name.is_empty() {
                m.add(&name);
                row.set_text("");
            }
        });
        let add_box = gtk::ListBox::builder()
            .css_classes(["boxed-list"])
            .selection_mode(gtk::SelectionMode::None)
            .margin_top(12)
            .build();
        add_box.append(&add);
        models.add(&add_box);

        // Say whether there is a key already, without showing it.
        for (provider, row, title) in [
            (Provider::Jev, &p.jev, tr("TypeSafe API key (stored; type to change it)")),
            (Provider::OpenAi, &p.openai, tr("OpenAI API key (stored; type to change it)")),
        ] {
            let (svc, row) = (service.clone(), row.clone());
            glib::spawn_future_local(async move {
                let has = run_bg(async move { svc.has_translation_key(provider).await }).await;
                if has.unwrap_or(false) {
                    row.set_title(title);
                }
            });
        }
        p
    }

    fn typed(row: &adw::PasswordEntryRow) -> Option<String> {
        Some(row.text().trim().to_string()).filter(|s| !s.is_empty())
    }

    pub fn apply(&self, c: &mut Config) {
        let (models, model) = self.models.names.borrow().clone();
        let view = TranslationView::ALL.get(self.view.selected() as usize);
        c.translation = TranslationConfig {
            enabled: self.enabled.is_active(),
            model,
            models,
            view: view.copied().unwrap_or_default(),
        };
    }

    /// Stores the keys that were typed.
    pub fn save_keys(&self) {
        for (provider, row) in [(Provider::Jev, &self.jev), (Provider::OpenAi, &self.openai)] {
            let Some(key) = Self::typed(row) else { continue };
            let svc = self.service.clone();
            crate::RUNTIME.spawn(async move {
                if let Err(e) = svc.set_translation_key(provider, &key).await {
                    tracing::error!(error = %e, "could not store the API key");
                }
            });
        }
    }

    /// Checks both keys and the chosen model, before saving them.
    fn test_row(&self) -> adw::ActionRow {
        let row = adw::ActionRow::builder()
            .use_markup(false)
            .title(tr("Check the keys"))
            .subtitle(tr("And that OpenAI has the marked model. It costs nothing"))
            .build()
            .with_icon("network-transmit-receive-symbolic");
        let button = gtk::Button::builder().label(tr("Check")).valign(gtk::Align::Center).build();
        row.add_suffix(&button);
        let (p, result) = (self.clone(), row.clone());
        button.connect_clicked(move |b| {
            b.set_sensitive(false);
            result.set_subtitle(tr("Connecting…"));
            let (svc, model) = (p.service.clone(), p.models.names.borrow().1.clone());
            let (jev, openai) = (Self::typed(&p.jev), Self::typed(&p.openai));
            let (b, result) = (b.clone(), result.clone());
            glib::spawn_future_local(async move {
                let r = run_bg(async move {
                    svc.test_translation(Provider::Jev, jev.as_deref(), "").await?;
                    svc.test_translation(Provider::OpenAi, openai.as_deref(), &model).await
                })
                .await;
                b.set_sensitive(true);
                result.set_subtitle(&match r {
                    Ok(()) => tr("Both keys work").to_string(),
                    Err(e) => trf!("It does not work: {e}", e = e),
                });
            });
        });
        row
    }
}
