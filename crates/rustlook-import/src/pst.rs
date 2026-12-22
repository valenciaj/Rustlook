// SPDX-License-Identifier: GPL-3.0-or-later
//! Outlook PST/OST files. They are converted to mbox with `readpst` (package `pst-utils`,
//! libpst), which turns MAPI properties into MIME with attachments.

use crate::{Error, Result};
use std::path::Path;
use std::process::Command;

/// Converts `pst` into an mbox tree in `out` (`Folder/mbox`, like `readpst -r`).
pub fn convert(readpst: &str, pst: &Path, out: &Path) -> Result<()> {
    if !pst.is_file() {
        return Err(Error::NotFound(pst.to_path_buf()));
    }
    let output = Command::new(readpst)
        // -q no progress, -r folder tree,
        // -b without the .rtf of Outlook's attachments.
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
