// SPDX-License-Identifier: GPL-3.0-or-later
//! Strip in the reader to translate the open message, and the body of the message, which it
//! changes for the translation or shows together with it.

use crate::link_address::Judge;
use crate::run_bg;
use adw::prelude::*;
use gtk::glib;
use rustlook_core::config::TranslationView;
use rustlook_i18n::{tr, trf};
use rustlook_service::Service;
use rustlook_service::translate::{Detected, Translation as Translated};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

/// What is read of a message: its HTML (with its images inside) or, without it, its text.
pub struct Body {
    pub text: String,
    pub html: Option<String>,
}

pub struct Translation {
    pub bar: gtk::Widget,
    /// Where the message is read.
    pub area: gtk::Widget,
    state: Rc<State>,
}

struct State {
    service: Arc<Service>,
    message_id: i64,
    toasts: adw::ToastOverlay,
    subject: gtk::Label,
    original_subject: String,
    /// Weak because the strip keeps this alive.
    bar: glib::WeakRef<gtk::Box>,
    label: gtk::Label,
    spinner: gtk::Spinner,
    button: adw::SplitButton,
    area: adw::Bin,
    original: RefCell<Body>,
    /// For the links of both the original and the translation.
    judge: Judge,
    language: RefCell<Option<Detected>>,
    translated: RefCell<Option<Translated>>,
    /// The translation is on screen.
    showing: Cell<bool>,
    /// Its content must not leave the computer.
    private: Cell<bool>,
}

impl Translation {
    /// The strip is hidden until it is known that the message is in another language.
    pub fn new(
        service: &Arc<Service>,
        message_id: i64,
        subject: &gtk::Label,
        toasts: &adw::ToastOverlay,
        original: Body,
        judge: Judge,
    ) -> Self {
        let bar = gtk::Box::builder().spacing(8).visible(false).css_classes(["card"]).build();
        let image = gtk::Image::from_icon_name("preferences-desktop-locale-symbolic");
        image.set_margin_start(10);
        let label = gtk::Label::builder().wrap(true).xalign(0.0).hexpand(true).build();
        let spinner = gtk::Spinner::new();
        let button = adw::SplitButton::builder()
            .label(tr("Translate"))
            .dropdown_tooltip(tr("Translate with another model"))
            .margin_top(4)
            .margin_bottom(4)
            .margin_end(4)
            .css_classes(["flat"])
            .build();
        bar.append(&image);
        bar.append(&label);
        bar.append(&spinner);
        bar.append(&button);
        let area = adw::Bin::builder().vexpand(true).hexpand(true).build();
        let state = Rc::new(State {
            service: service.clone(),
            message_id,
            toasts: toasts.clone(),
            subject: subject.clone(),
            original_subject: subject.text().into(),
            bar: bar.downgrade(),
            label,
            spinner,
            button,
            area: area.clone(),
            original: RefCell::new(original),
            judge,
            language: RefCell::default(),
            translated: RefCell::default(),
            showing: Cell::default(),
            private: Cell::default(),
        });
        state.show();
        let weak = Rc::downgrade(&state);
        state.button.connect_clicked(move |_| {
            if let Some(s) = weak.upgrade() {
                s.clicked();
            }
        });
        if service.settings().translation.enabled {
            state.models();
            state.detect();
        }
        // The state lives as long as the strip, which is what the user sees.
        let keep = state.clone();
        bar.connect_destroy(move |_| {
            let _ = &keep;
        });
        Self { bar: bar.upcast(), area: area.upcast(), state }
    }

    /// Changes the content once a protected message is opened. What was encrypted is never
    /// offered for translation.
    pub fn replace_original(&self, body: Body, encrypted: bool) {
        *self.state.original.borrow_mut() = body;
        if encrypted {
            self.state.private.set(true);
            self.state.showing.set(false);
            self.state.set_visible(false);
        }
        self.state.show();
    }
}

impl State {
    fn set_visible(&self, visible: bool) {
        if let Some(bar) = self.bar.upgrade() {
            bar.set_visible(visible);
        }
    }

    fn detect(self: &Rc<Self>) {
        let (weak, svc, id) = (Rc::downgrade(self), self.service.clone(), self.message_id);
        glib::spawn_future_local(async move {
            let found = run_bg(async move { svc.message_language(id).await }).await;
            // It is gone if another message was opened in the meantime.
            let Some(s) = weak.upgrade().filter(|s| !s.private.get()) else { return };
            match found {
                Ok(Some(d)) if d.foreign => {
                    let text = match d.name.as_str() {
                        "" => tr("This message is in another language.").to_string(),
                        name => trf!("This message is in {language}.", language = name),
                    };
                    s.label.set_label(&text);
                    *s.language.borrow_mut() = Some(d);
                    s.set_visible(true);
                }
                Ok(_) => {}
                // It can be translated anyway.
                Err(e) => {
                    s.label
                        .set_label(&trf!("The language of the message is not known: {e}", e = e));
                    s.set_visible(true);
                }
            }
        });
    }

    /// Menu of the button, with the models of Preferences.
    fn models(self: &Rc<Self>) {
        let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let popover = gtk::Popover::builder().child(&list).css_classes(["menu"]).build();
        for model in self.service.settings().translation.models {
            let b = gtk::Button::builder()
                .child(&crate::icons::content("preferences-desktop-locale-symbolic", &model))
                .css_classes(["flat"])
                .build();
            let (weak, popover) = (Rc::downgrade(self), popover.downgrade());
            b.connect_clicked(move |_| {
                if let Some(p) = popover.upgrade() {
                    p.popdown();
                }
                if let Some(s) = weak.upgrade() {
                    s.translate(Some(model.clone()));
                }
            });
            list.append(&b);
        }
        self.button.set_popover(Some(&popover));
    }

    fn clicked(self: &Rc<Self>) {
        if self.translated.borrow().is_none() {
            return self.translate(None);
        }
        self.showing.set(!self.showing.get());
        self.show();
    }

    fn translate(self: &Rc<Self>, model: Option<String>) {
        self.button.set_sensitive(false);
        self.spinner.set_spinning(true);
        let (weak, svc, id) = (Rc::downgrade(self), self.service.clone(), self.message_id);
        glib::spawn_future_local(async move {
            let r = run_bg(async move { svc.translate_message(id, model.as_deref()).await }).await;
            let Some(s) = weak.upgrade().filter(|s| !s.private.get()) else { return };
            s.button.set_sensitive(true);
            s.spinner.set_spinning(false);
            match r {
                Ok(t) => {
                    let from = s.language.borrow().as_ref().map(|d| d.name.clone());
                    s.label.set_label(&match from.filter(|n| !n.is_empty()) {
                        Some(name) => trf!(
                            "Translated from {language} with {model}.",
                            language = name,
                            model = t.model
                        ),
                        None => trf!("Translated with {model}.", model = t.model),
                    });
                    *s.translated.borrow_mut() = Some(t);
                    s.showing.set(true);
                    s.show();
                }
                Err(e) => s.toasts.add_toast(
                    adw::Toast::builder()
                        .title(trf!("Could not translate: {e}", e = e))
                        .use_markup(false)
                        .timeout(8)
                        .build(),
                ),
            }
        });
    }

    /// Puts on screen the original, the translation or both.
    fn show(&self) {
        let c = self.service.settings();
        let remote = c.reading.remote_images;
        let original = || {
            let o = self.original.borrow();
            crate::mail_view::body_view(&o.text, o.html.as_deref(), remote, self.judge.clone())
        };
        let translated = self.translated.borrow();
        let on = translated.as_ref().filter(|_| self.showing.get());
        let view = c.translation.view;
        // With both on screen, the translated subject goes above its text.
        let subject = on.filter(|t| view == TranslationView::Replace && !t.subject.is_empty());
        self.subject.set_label(subject.map_or(&self.original_subject, |t| &t.subject));
        if translated.is_some() {
            self.button.set_label(match (on.is_some(), view) {
                (false, _) => tr("Show translation"),
                (true, TranslationView::Replace) => tr("Show original"),
                (true, _) => tr("Hide translation"),
            });
        }
        let Some(t) = on else { return self.area.set_child(Some(&original())) };
        let atts = self.service.store().attachments(self.message_id).unwrap_or_default();
        let html =
            t.html.as_ref().map(|h| crate::attachments::inline_images(h, &self.service, &atts));
        let text = t.text.as_deref().unwrap_or_default();
        let translation =
            crate::mail_view::body_view(text, html.as_deref(), remote, self.judge.clone());
        if view == TranslationView::Replace {
            return self.area.set_child(Some(&translation));
        }
        let original = titled(tr("Original"), &original());
        let title = match t.subject.as_str() {
            "" => tr("Translation").to_string(),
            subject => trf!("Translation: {subject}", subject = subject),
        };
        let translation = titled(&title, &translation);
        let both = |orientation, start: &gtk::Box, end: &gtk::Box| {
            gtk::Paned::builder()
                .orientation(orientation)
                .start_child(start)
                .end_child(end)
                .shrink_start_child(false)
                .shrink_end_child(false)
                .build()
        };
        self.area.set_child(Some(&match view {
            TranslationView::SideBySide => {
                both(gtk::Orientation::Horizontal, &original, &translation)
            }
            _ => both(gtk::Orientation::Vertical, &translation, &original),
        }));
    }
}

fn titled(title: &str, body: &gtk::Widget) -> gtk::Box {
    let b = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .hexpand(true)
        .vexpand(true)
        .margin_start(6)
        .margin_end(6)
        .width_request(120)
        .height_request(80)
        .build();
    let label = gtk::Label::builder()
        .label(title)
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .tooltip_text(title)
        .css_classes(["heading"])
        .build();
    b.append(&label);
    b.append(body);
    b
}
