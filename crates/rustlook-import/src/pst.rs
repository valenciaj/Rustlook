// SPDX-License-Identifier: GPL-3.0-or-later
//! Ficheros PST/OST de Outlook. Se convierten a mbox con `readpst` (paquete
//! `pst-utils`, libpst), que pasa las propiedades MAPI a MIME con adjuntos.

use crate::{Error, Result};
use std::path::Path;
use std::process::Command;

/// Convierte `pst` a un árbol de mbox en `out` (`Carpeta/mbox`, como `readpst -r`).
pub fn convert(readpst: &str, pst: &Path, out: &Path) -> Result<()> {
    if !pst.is_file() {
        return Err(Error::NotFound(pst.to_path_buf()));
    }
    let output = Command::new(readpst)
        // -q sin progreso, -r árbol de carpetas,
        // -b sin el .rtf de los adjuntos de Outlook.
        .args(["-q", "-r", "-b", "-o"])
        .arg(out)
        .arg(pst)
        .output()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => Error::NoReadpst(readpst.to_string()),
            _ => Error::Io(e),
        })?;
    if !output.status.success() {
        let msg = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(Error::Pst(if msg.is_empty() { output.status.to_string() } else { msg }));
    }
    Ok(())
}
