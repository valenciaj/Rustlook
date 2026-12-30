// SPDX-License-Identifier: GPL-3.0-or-later
//! The original message in the composer, with its formatting, below what is being written.

use crate::rich_editor::{Content, Editor};
use adw::prelude::*;
use rustlook_core::rich::RichText;
use rustlook_core::{AttachmentData, OutgoingMessage, quote};
use rustlook_i18n::tr;
use std::cell::RefCell;
use std::rc::Rc;

/// The least it can have; it shares the free space with the text.
const HEIGHT: i32 = 160;

struct Original {
    html: String,
    text: String,
    images: Vec<AttachmentData>,
}

/// Takes the original out of a message to be edited, which is left with what the user wrote.
fn take(draft: &mut OutgoingMessage) -> Option<Original> {
    let known = |id: &str| draft.attachments.iter().any(|a| a.content_id.as_deref() == Some(id));
    let (own, html) = quote::split(draft.body_html.as_deref()?, known)?;
    let text = quote::plain(&draft.body_text, &html);
    // The same image can also be in what the user wrote.
    let images = draft.attachments.iter().filter(|a| quote::shows(&html, a)).cloned().collect();
    draft.attachments.retain(|a| !quote::shows(&html, a) || quote::shows(&own, a));
    draft.body_text = RichText::from_html(&own).to_plain();
    draft.body_html = Some(own);
    Some(Original { html, text, images })
}

pub struct QuoteView {
    /// Goes below the text. Hidden if there is no original.
    pub widget: gtk::Box,
    original: RefCell<Option<Original>>,
    edit: gtk::Button,
    remove: gtk::Button,
}

impl QuoteView {
    /// Takes the original out of `draft`, if it has one with its formatting.
    pub fn new(draft: &mut OutgoingMessage) -> Rc<Self> {
        let original = take(draft);
        let widget = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["card"])
            .overflow(gtk::Overflow::Hidden)
            .visible(original.is_some())
            .build();
        let title = gtk::Label::builder()
            .label(tr("Original message"))
            .xalign(0.0)
            .hexpand(true)
            .css_classes(["heading"])
            .margin_start(6)
            .build();
        let edit = gtk::Button::builder()
            .icon_name("document-edit-symbolic")
            .tooltip_text(tr("Edit the original (tables, colors and fonts are lost)"))
            .build();
        let remove = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text(tr("Remove the original"))
            .build();
        let bar = gtk::Box::builder().css_classes(["toolbar"]).build();
        bar.append(&title);
        bar.append(&edit);
        bar.append(&remove);
        widget.append(&bar);
        widget.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        if let Some(o) = &original {
            let html = crate::attachments::inline_images_data(&o.html, &o.images);
            // What is remote is not loaded: here it would tell the sender about the reply.
            let page = crate::html_view::new(&html, false, crate::link_address::no_judge());
            page.set_height_request(HEIGHT);
            widget.append(&page);
        }
        Rc::new(Self { widget, original: RefCell::new(original), edit, remove })
    }

    /// Connects the buttons. `changed` receives the images that go back to being attachments.
    pub fn connect(
        self: &Rc<Self>,
        editor: &Rc<Editor>,
        changed: impl Fn(Vec<AttachmentData>) + 'static,
    ) {
        let changed = Rc::new(changed);
        let (view, editor, told) = (Rc::downgrade(self), editor.clone(), changed.clone());
        self.edit.connect_clicked(move |_| {
            let Some(o) = view.upgrade().and_then(|v| v.take()) else { return };
            told(editor.append_html(&o.html, &o.images));
        });
        let view = Rc::downgrade(self);
        self.remove.connect_clicked(move |_| {
            if view.upgrade().and_then(|v| v.take()).is_some() {
                changed(Vec::new());
            }
        });
    }

    fn take(&self) -> Option<Original> {
        self.widget.set_visible(false);
        self.original.take()
    }

    /// Adds the original to what the user wrote.
    pub fn add_to(&self, own: Content) -> Content {
        let original = self.original.borrow();
        let Some(o) = original.as_ref() else { return own };
        let html = own.html.unwrap_or_else(|| RichText::from_plain(&own.text).to_html());
        let mut images = own.images;
        for i in &o.images {
            if !images.iter().any(|a| a.content_id == i.content_id) {
                images.push(i.clone());
            }
        }
        Content {
            text: format!("{}\n\n{}", own.text.trim_end(), o.text),
            html: Some(quote::join(&html, &o.html)),
            images,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separates_what_the_user_wrote() {
        let image = |id: &str| AttachmentData {
            filename: Some(format!("{id}.png")),
            content_type: "image/png".into(),
            content_id: Some(id.into()),
            data: vec![1],
        };
        let own = "<html><body>\n<div>Hola <img src=\"cid:a\"><img src=\"cid:b\"></div>\n</body></html>\n";
        let original = quote::cited(
            "Ana:",
            "<table><tr><td>x<img src=\"cid:b\"><img src=\"cid:c\"></td></tr></table>",
        );
        let mut draft = OutgoingMessage {
            body_text: "Hola [a.png][b.png]\n\nAna:\n> x\n".into(),
            body_html: Some(quote::join(own, &original)),
            attachments: ["a", "b", "c", "d"].map(image).into(),
            ..Default::default()
        };
        let o = take(&mut draft).unwrap();
        assert_eq!(o.text, "Ana:\n> x\n");
        assert!(o.html.contains("<table>"), "{}", o.html);
        let ids = |l: &[AttachmentData]| {
            l.iter().filter_map(|a| a.content_id.clone()).collect::<Vec<_>>().join("")
        };
        assert_eq!((ids(&o.images), ids(&draft.attachments)), ("bc".into(), "abd".into()));
        assert!(draft.body_text.starts_with("Hola [") && !draft.body_text.contains("Ana"));
        assert!(!draft.body_html.as_ref().unwrap().contains("table"));
        // Nothing left to take.
        assert!(take(&mut draft).is_none());
    }
}
