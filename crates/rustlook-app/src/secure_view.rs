// SPDX-License-Identifier: GPL-3.0-or-later
//! Encryption and signature status of a message in the reader.

use adw::prelude::*;
use rustlook_core::{CryptoMethod, Protection, SignatureStatus};
use rustlook_i18n::trf;

/// Status text: (icon, sentence, CSS class).
pub fn describe(p: &Protection) -> (&'static str, String, &'static str) {
    let system = match p.method {
        CryptoMethod::Pgp => "OpenPGP",
        CryptoMethod::Smime => "S/MIME",
    };
    if let Some(e) = &p.error {
        return (
            "dialog-error-symbolic",
            trf!("Encrypted with {system}. Cannot be read: {e}", system = system, e = e),
            "error",
        );
    }
    let enc = if p.encrypted {
        trf!("Encrypted with {system}", system = system)
    } else {
        trf!("Signed with {system}", system = system)
    };
    match &p.signature {
        None => ("channel-secure-symbolic", trf!("{enc}. Not signed.", enc = enc), "accent"),
        Some(SignatureStatus::Good { signer, .. }) => (
            "emblem-ok-symbolic",
            if p.encrypted {
                trf!("{enc} and signed by {signer}.", enc = enc, signer = signer)
            } else {
                trf!("Valid signature from {signer}.", signer = signer)
            },
            "success",
        ),
        Some(SignatureStatus::Unknown) => (
            "dialog-question-symbolic",
            trf!(
                "{enc}. The signature matches, but the signer cannot be verified (their key \
                    is missing or not from an authority).",
                enc = enc
            ),
            "warning",
        ),
        Some(SignatureStatus::Bad { reason }) => (
            "dialog-warning-symbolic",
            trf!("{enc}. Invalid signature! {reason}.", enc = enc, reason = reason),
            "error",
        ),
    }
}

pub fn banner(p: &Protection) -> gtk::Widget {
    let (icon, text, class) = describe(p);
    let row = gtk::Box::builder().spacing(8).css_classes(["card"]).build();
    row.set_margin_bottom(4);
    let image = gtk::Image::from_icon_name(icon);
    image.add_css_class(class);
    image.set_margin_start(10);
    let label = gtk::Label::builder().label(&text).wrap(true).xalign(0.0).hexpand(true).build();
    label.add_css_class(class);
    label.set_margin_top(8);
    label.set_margin_bottom(8);
    label.set_margin_end(10);
    row.append(&image);
    row.append(&label);
    if let Some(SignatureStatus::Good { fingerprint, .. }) = &p.signature {
        row.set_tooltip_text(Some(&trf!("Fingerprint: {fingerprint}", fingerprint = fingerprint)));
    }
    row.upcast()
}
