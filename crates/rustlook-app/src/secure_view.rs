// SPDX-License-Identifier: GPL-3.0-or-later
//! Estado de cifrado y firma de un mensaje en el lector.

use adw::prelude::*;
use rustlook_core::{CryptoMethod, Protection, SignatureStatus};

/// Texto del estado: (icono, frase, clase CSS).
pub fn describe(p: &Protection) -> (&'static str, String, &'static str) {
    let system = match p.method {
        CryptoMethod::Pgp => "OpenPGP",
        CryptoMethod::Smime => "S/MIME",
    };
    if let Some(e) = &p.error {
        return (
            "dialog-error-symbolic",
            format!("Cifrado con {system}. No se puede leer: {e}"),
            "error",
        );
    }
    let enc =
        if p.encrypted { format!("Cifrado con {system}") } else { format!("Firmado con {system}") };
    match &p.signature {
        None => ("channel-secure-symbolic", format!("{enc}. Sin firma."), "accent"),
        Some(SignatureStatus::Good { signer, .. }) => (
            "emblem-ok-symbolic",
            if p.encrypted {
                format!("{enc} y firmado por {signer}.")
            } else {
                format!("Firma válida de {signer}.")
            },
            "success",
        ),
        Some(SignatureStatus::Unknown) => (
            "dialog-question-symbolic",
            format!(
                "{enc}. La firma cuadra, pero no se puede comprobar quién firma (falta su clave o no es de una autoridad)."
            ),
            "warning",
        ),
        Some(SignatureStatus::Bad { reason }) => {
            ("dialog-warning-symbolic", format!("{enc}. ¡Firma no válida! {reason}."), "error")
        }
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
        row.set_tooltip_text(Some(&format!("Huella: {fingerprint}")));
    }
    row.upcast()
}
