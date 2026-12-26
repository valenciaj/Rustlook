// SPDX-License-Identifier: GPL-3.0-or-later
//! Opening an attachment with the default program of the system.
//!
//! The program needs a file, so a read-only copy goes to a private folder of the cache, which is
//! emptied when Rustlook starts and quits. The copy is read-only so that nobody loses changes
//! made to a file that is going to disappear: programs ask for another place to save them.

use adw::prelude::*;
use gtk::gio;
use rustlook_i18n::{tr, trf};
use std::io;
use std::path::{Path, PathBuf};

/// Extensions of files that can run code when opened: programs, scripts, installers, shortcuts,
/// disk images (their contents skip the system's own warnings) and Office files with macros.
const DANGEROUS: &[&str] = &[
    // Windows
    "appinstaller",
    "application",
    "appref-ms",
    "appx",
    "appxbundle",
    "bat",
    "chm",
    "cmd",
    "com",
    "cpl",
    "diagcab",
    "dll",
    "exe",
    "gadget",
    "hlp",
    "hta",
    "inf",
    "ins",
    "isp",
    "jse",
    "lnk",
    "msc",
    "msi",
    "msix",
    "msixbundle",
    "msp",
    "mst",
    "pif",
    "ps1",
    "ps1xml",
    "psc1",
    "psd1",
    "psm1",
    "rdp",
    "reg",
    "scf",
    "scr",
    "sct",
    "settingcontent-ms",
    "shb",
    "shs",
    "url",
    "vb",
    "vbe",
    "vbs",
    "ws",
    "wsc",
    "wsf",
    "wsh",
    "xbap",
    "xll",
    // macOS
    "action",
    "app",
    "command",
    "dmg",
    "fileloc",
    "inetloc",
    "mobileconfig",
    "mpkg",
    "osx",
    "pkg",
    "scpt",
    "scptd",
    "terminal",
    "tool",
    "webloc",
    "workflow",
    // Linux
    "appimage",
    "bin",
    "deb",
    "desktop",
    "elf",
    "flatpak",
    "flatpakref",
    "flatpakrepo",
    "rpm",
    "run",
    "snap",
    "so",
    // Any system
    "bash",
    "csh",
    "fish",
    "img",
    "iso",
    "jar",
    "jnlp",
    "js",
    "ksh",
    "mjs",
    "php",
    "pl",
    "py",
    "pyc",
    "pyw",
    "pyz",
    "rb",
    "sh",
    "vhd",
    "vhdx",
    "zsh",
    // Office with macros
    "accdb",
    "accde",
    "ade",
    "adp",
    "docm",
    "dotm",
    "mdb",
    "mde",
    "one",
    "potm",
    "ppam",
    "ppsm",
    "pptm",
    "sldm",
    "slk",
    "xlam",
    "xlsb",
    "xlsm",
    "xltm",
];

/// Whether opening the file can run code. The content is checked too, as the name may lie.
fn is_dangerous(name: &str, data: &[u8]) -> bool {
    let extension = name.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_default();
    DANGEROUS.contains(&extension.as_str()) || is_program(data)
}

/// Programs of Linux, Windows and macOS, and scripts with their interpreter.
fn is_program(data: &[u8]) -> bool {
    // "MZ" alone could start a text: programs have the offset of their real header at 0x3c.
    let windows = data.starts_with(b"MZ")
        && data.get(0x3c..0x40).is_some_and(|b| {
            let at = u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize;
            data.get(at..).is_some_and(|rest| rest.starts_with(b"PE\0\0"))
        });
    let macos: [&[u8]; 3] = [b"\xcf\xfa\xed\xfe", b"\xce\xfa\xed\xfe", b"\xca\xfe\xba\xbe"];
    windows
        || data.starts_with(b"\x7fELF")
        || data.starts_with(b"#!")
        || macos.iter().any(|magic| data.starts_with(magic))
}

/// Name for the copy. The sender chooses the original, so it cannot leave the folder, hide its
/// extension (with characters that change the direction of the text) or be a Windows device.
fn safe_name(name: &str) -> String {
    let clean: String = name
        .chars()
        .filter(|c| {
            !matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
        })
        .map(|c| if c.is_control() || r#"/\:*?"<>|"#.contains(c) { '_' } else { c })
        .collect();
    // Windows drops the final dots and spaces: "a.exe." is a program.
    let clean = clean.trim().trim_end_matches(['.', ' ']).trim_start_matches('.');
    let (stem, extension) = match clean.rsplit_once('.') {
        Some((stem, e)) if e.len() <= 20 => (stem, format!(".{e}")),
        _ => (clean, String::new()),
    };
    // File systems allow 255 bytes; characters take up to four.
    let stem: String = stem.chars().take(55).collect();
    let device = stem.split('.').next().unwrap_or_default().trim_end().to_uppercase();
    let numbered =
        |prefix| device.strip_prefix(prefix).is_some_and(|n: &str| n.chars().count() == 1);
    let reserved = matches!(device.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || numbered("COM")
        || numbered("LPT");
    match (stem.is_empty(), reserved) {
        (true, _) => format!("adjunto{extension}"),
        (_, true) => format!("_{stem}{extension}"),
        _ => format!("{stem}{extension}"),
    }
}

fn folder() -> Result<PathBuf, String> {
    let cache = rustlook_service::default_cache_dir().map_err(|e| e.to_string())?;
    Ok(cache.join("attachments"))
}

/// Deletes the copies. Those that Windows does not let go, because a program has them open, are
/// left for the next time.
pub fn clean() {
    let Ok(folder) = folder() else { return };
    if let Err(e) = std::fs::remove_dir_all(&folder)
        && e.kind() != io::ErrorKind::NotFound
    {
        tracing::warn!(error = %e, "could not delete the copies of the opened attachments");
    }
}

/// Writes the copy in a new folder inside `folder`, so that equal names do not clash.
fn write_copy(folder: &Path, name: &str, data: &[u8]) -> io::Result<PathBuf> {
    rustlook_service::create_private_dir(folder)?;
    let mut n = 1;
    let own = loop {
        let own = folder.join(n.to_string());
        match std::fs::create_dir(&own) {
            Ok(()) => break own,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => n += 1,
            Err(e) => return Err(e),
        }
    };
    let path = own.join(name);
    std::fs::write(&path, data)?;
    mark_as_downloaded(&path);
    let mut permissions = std::fs::metadata(&path)?.permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(&path, permissions)?;
    Ok(path)
}

/// Tells the system that the file comes from outside, as browsers do: Windows and Office then
/// open it with their own protections, and macOS checks it.
fn mark_as_downloaded(_path: &Path) {
    #[cfg(windows)]
    {
        let mut stream = _path.as_os_str().to_owned();
        stream.push(":Zone.Identifier");
        if let Err(e) = std::fs::write(stream, "[ZoneTransfer]\r\nZoneId=3\r\n") {
            tracing::warn!(error = %e, "could not mark the attachment as downloaded");
        }
    }
    #[cfg(target_os = "macos")]
    {
        let now = chrono::Utc::now().timestamp();
        let marked = std::process::Command::new("/usr/bin/xattr")
            .args(["-w", "com.apple.quarantine", &format!("0081;{now:x};Rustlook;")])
            .arg(_path)
            .status();
        if !marked.is_ok_and(|s| s.success()) {
            tracing::warn!("could not mark the attachment as downloaded");
        }
    }
}

/// Opens the attachment, asking first if it is dangerous.
pub async fn open(parent: &impl IsA<gtk::Widget>, name: &str, data: Vec<u8>) -> Result<(), String> {
    let name = safe_name(name);
    if is_dangerous(&name, &data) && !confirm(parent, &name).await {
        return Ok(());
    }
    let folder = folder()?;
    let path = crate::run_bg(async move { write_copy(&folder, &name, &data) })
        .await
        .map_err(|e| e.to_string())?;
    let window = parent.root().and_downcast::<gtk::Window>();
    match gtk::FileLauncher::new(Some(&gio::File::for_path(path)))
        .launch_future(window.as_ref())
        .await
    {
        // The user closed the system's dialog to choose a program.
        Err(e) if !e.matches(gtk::DialogError::Dismissed) => Err(e.to_string()),
        _ => Ok(()),
    }
}

async fn confirm(parent: &impl IsA<gtk::Widget>, name: &str) -> bool {
    let text = trf!(
        "“{name}” can run programs on this computer and damage it or steal your data. Open it only if you were expecting it and trust who sent it.",
        name = name
    );
    let alert = adw::AlertDialog::new(Some(tr("Open this file?")), Some(&text));
    alert.add_responses(&[("cancel", tr("Cancel")), ("open", tr("Open Anyway"))]);
    alert.set_response_appearance("open", adw::ResponseAppearance::Destructive);
    alert.set_default_response(Some("cancel"));
    alert.set_close_response("cancel");
    alert.choose_future(Some(parent)).await == "open"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dangerous_files() {
        for name in ["setup.exe", "Factura.PDF.EXE", "x.sh", "cuentas.xlsm", "a.desktop", "a.lnk"] {
            assert!(is_dangerous(name, b""), "{name}");
        }
        for name in ["factura.pdf", "foto.jpg", "notas.txt", "cuentas.xlsx", "sin extension"] {
            assert!(!is_dangerous(name, b"hola"), "{name}");
        }
    }

    #[test]
    fn dangerous_content_with_a_harmless_name() {
        let mut exe = vec![0; 0x44];
        exe[..2].copy_from_slice(b"MZ");
        exe[0x3c] = 0x40;
        exe[0x40..].copy_from_slice(b"PE\0\0");
        for data in [b"\x7fELF\x02".as_slice(), b"#!/bin/sh\n", b"\xcf\xfa\xed\xfe", &exe] {
            assert!(is_dangerous("foto.jpg", data));
        }
        assert!(!is_dangerous("notas.txt", b"MZ is how this text starts"));
    }

    #[test]
    fn safe_names() {
        assert_eq!(safe_name("factura.pdf"), "factura.pdf");
        assert_eq!(safe_name("../../.bashrc"), "_.._.bashrc");
        assert_eq!(safe_name(r"C:\a.txt"), "C__a.txt");
        assert_eq!(safe_name("a.exe. ."), "a.exe");
        assert_eq!(safe_name("foto\u{202e}gpj.exe"), "fotogpj.exe");
        assert_eq!(safe_name("con.txt"), "_con.txt");
        assert_eq!(safe_name("LPT1"), "_LPT1");
        assert_eq!(safe_name("contrato.pdf"), "contrato.pdf");
        assert_eq!(safe_name(".."), "adjunto");
        let long = safe_name(&format!("{}.pdf", "ñ".repeat(300)));
        assert!(long.len() <= 255 && long.ends_with(".pdf"));
    }

    #[test]
    fn copies_are_read_only_and_do_not_clash() {
        let folder =
            std::env::temp_dir().join(format!("rustlook-open-attachment-{}", std::process::id()));
        let a = write_copy(&folder, "a.txt", b"uno").unwrap();
        let b = write_copy(&folder, "a.txt", b"dos").unwrap();
        assert_eq!(std::fs::read(&a).unwrap(), b"uno");
        assert_eq!(std::fs::read(&b).unwrap(), b"dos");
        assert!(std::fs::metadata(&a).unwrap().permissions().readonly());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&folder).unwrap().permissions().mode() & 0o777, 0o700);
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
