// SPDX-License-Identifier: GPL-3.0-or-later
//! Find mail folders: a single mbox, a Thunderbird tree (`Folder` + `Folder.sbd/`), the
//! output of `readpst -r` (`Folder/mbox`) or Maildir folders (`cur/`, `new/`), and
//! Thunderbird profiles.

use crate::{Error, Result};
use std::path::{Path, PathBuf};

/// A source folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceFolder {
    /// Name of each level, from the imported root (e.g. `["Archive", "2023"]`).
    pub path: Vec<String>,
    pub kind: FolderKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FolderKind {
    /// Mbox file.
    Mbox(PathBuf),
    /// Maildir directory (with `cur/` and `new/`).
    Maildir(PathBuf),
}

/// Thunderbird and readpst files that are not mail.
fn is_metadata(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    const EXT: &[&str] = &[
        ".msf", ".dat", ".json", ".html", ".htm", ".sqlite", ".js", ".ini", ".txt", ".vcf", ".ics",
        ".log", ".bak", ".lock", ".xml", ".rdf", ".mab",
    ];
    lower.starts_with('.')
        || EXT.iter().any(|e| lower.ends_with(e))
        || matches!(lower.as_str(), "contacts" | "calendar" | "journal" | "msgfilterrules")
}

fn is_maildir(dir: &Path) -> bool {
    dir.join("cur").is_dir() && dir.join("new").is_dir()
}

/// Finds mail folders in `root` (an mbox file or a directory).
pub fn scan(root: &Path) -> Result<Vec<SourceFolder>> {
    if root.is_file() {
        if !crate::mbox::is_mbox(root) {
            return Err(Error::NotMail(root.to_path_buf()));
        }
        let name = root
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "mbox".into());
        return Ok(vec![SourceFolder { path: vec![name], kind: FolderKind::Mbox(root.into()) }]);
    }
    if !root.is_dir() {
        return Err(Error::NotFound(root.to_path_buf()));
    }
    let mut out = Vec::new();
    walk(root, &[], &mut out)?;
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

fn walk(dir: &Path, prefix: &[String], out: &mut Vec<SourceFolder>) -> Result<()> {
    if is_maildir(dir) {
        out.push(SourceFolder { path: prefix.to_vec(), kind: FolderKind::Maildir(dir.into()) });
    }
    let mut entries: Vec<_> = std::fs::read_dir(dir)?.filter_map(|e| e.ok()).collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let name = e.file_name().to_string_lossy().into_owned();
        let path = e.path();
        let Ok(ft) = std::fs::metadata(&path).map(|m| m.file_type()) else { continue };
        if ft.is_dir() {
            if matches!(name.as_str(), "cur" | "new" | "tmp") && is_maildir(dir) {
                continue;
            }
            // Thunderbird: "Folder.sbd" holds the subfolders of "Folder".
            let level = name.strip_suffix(".sbd").unwrap_or(&name).to_string();
            let mut p = prefix.to_vec();
            p.push(level);
            walk(&path, &p, out)?;
        } else if ft.is_file() && !is_metadata(&name) {
            if !crate::mbox::is_mbox(&path) {
                continue;
            }
            let mut p = prefix.to_vec();
            // readpst -r: "Folder/mbox" is the mail of "Folder".
            if !(name == "mbox" && !prefix.is_empty()) {
                p.push(name.strip_suffix(".mbox").unwrap_or(&name).to_string());
            }
            out.push(SourceFolder { path: p, kind: FolderKind::Mbox(path) });
        }
    }
    Ok(())
}

/// Flags in a Maildir file name (`1.host:2,FS` → `FS`). Windows does not allow `:` in names:
/// there, programs write `;` or `!` instead.
fn maildir_flags(name: &str) -> &str {
    [":2,", ";2,", "!2,"].iter().find_map(|s| name.rsplit_once(s)).map_or("", |(_, f)| f)
}

/// Files of a Maildir (`cur/` and `new/`), with the flags from the name.
pub fn maildir_files(dir: &Path) -> Result<Vec<(PathBuf, String)>> {
    let mut out = Vec::new();
    for sub in ["cur", "new"] {
        let Ok(rd) = std::fs::read_dir(dir.join(sub)) else { continue };
        for e in rd.filter_map(|e| e.ok()) {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let flags = maildir_flags(&name).to_string();
            out.push((e.path(), flags));
        }
    }
    out.sort();
    Ok(out)
}

/// Thunderbird profile found on the computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThunderbirdProfile {
    pub name: String,
    pub path: PathBuf,
    pub default: bool,
}

/// Directories where Thunderbird keeps `profiles.ini` (regular, Snap and Flatpak
/// on Linux; Windows; macOS).
pub fn thunderbird_dirs(home: &Path) -> Vec<PathBuf> {
    vec![
        home.join(".thunderbird"),
        home.join("snap/thunderbird/common/.thunderbird"),
        home.join(".var/app/org.mozilla.Thunderbird/.thunderbird"),
        home.join("AppData/Roaming/Thunderbird"),
        home.join("Library/Thunderbird"),
    ]
}

/// Thunderbird profiles in `home`.
pub fn thunderbird_profiles(home: &Path) -> Vec<ThunderbirdProfile> {
    let mut out = Vec::new();
    for base in thunderbird_dirs(home) {
        let Ok(ini) = std::fs::read_to_string(base.join("profiles.ini")) else { continue };
        out.extend(parse_profiles_ini(&base, &ini));
    }
    out.dedup_by(|a, b| a.path == b.path);
    out
}

fn parse_profiles_ini(base: &Path, ini: &str) -> Vec<ThunderbirdProfile> {
    #[derive(Default)]
    struct Section {
        name: Option<String>,
        path: Option<String>,
        relative: bool,
        default: bool,
        profile: bool,
    }
    let mut sections: Vec<Section> = Vec::new();
    let mut install_defaults = Vec::new();
    let mut in_install = false;
    for line in ini.lines().map(str::trim) {
        if let Some(h) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            in_install = h.starts_with("Install");
            sections.push(Section {
                profile: h.starts_with("Profile"),
                relative: true,
                ..Default::default()
            });
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        if in_install {
            if k == "Default" {
                install_defaults.push(v.to_string());
            }
            continue;
        }
        let Some(s) = sections.last_mut() else { continue };
        match k {
            "Name" => s.name = Some(v.into()),
            "Path" => s.path = Some(v.into()),
            "IsRelative" => s.relative = v != "0",
            "Default" => s.default = v == "1",
            _ => {}
        }
    }
    sections
        .into_iter()
        .filter(|s| s.profile)
        .filter_map(|s| {
            let rel = s.path?;
            let path = if s.relative { base.join(&rel) } else { PathBuf::from(&rel) };
            path.is_dir().then(|| ThunderbirdProfile {
                name: s.name.unwrap_or_else(|| rel.clone()),
                default: s.default || install_defaults.contains(&rel),
                path,
            })
        })
        .collect()
}

/// Mail folders of a Thunderbird profile: `Mail/` (POP accounts and Local Folders) and
/// `ImapMail/` (copies of IMAP accounts). Each account becomes a first level (`Local
/// Folders`, `imap.example.com`...).
pub fn scan_thunderbird_profile(profile: &Path) -> Result<Vec<SourceFolder>> {
    let mut out = Vec::new();
    let mut found = false;
    for sub in ["Mail", "ImapMail"] {
        let dir = profile.join(sub);
        if dir.is_dir() {
            found = true;
            out.extend(scan(&dir)?);
        }
    }
    if !found {
        return Err(Error::NotMail(profile.to_path_buf()));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn mbox(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "From - Mon Jan  2 10:00:00 2023\nSubject: x\n\nhola\n").unwrap();
    }

    #[test]
    fn thunderbird_tree() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("perfil");
        mbox(&p.join("Mail/Local Folders/Inbox"));
        fs::write(p.join("Mail/Local Folders/Inbox.msf"), "// msf").unwrap();
        mbox(&p.join("Mail/Local Folders/Archivo.sbd/2023"));
        fs::write(p.join("Mail/Local Folders/Archivo"), "").unwrap(); // empty: not an mbox
        fs::write(p.join("Mail/Local Folders/msgFilterRules.dat"), "x").unwrap();
        mbox(&p.join("ImapMail/imap.ejemplo.es/INBOX"));
        let found = scan_thunderbird_profile(&p).unwrap();
        let paths: Vec<String> = found.iter().map(|f| f.path.join("/")).collect();
        assert_eq!(
            paths,
            ["Local Folders/Archivo/2023", "Local Folders/Inbox", "imap.ejemplo.es/INBOX"]
        );
        assert!(scan_thunderbird_profile(d.path()).is_err());
    }

    #[test]
    fn readpst_tree_and_single_file() {
        let d = tempfile::tempdir().unwrap();
        mbox(&d.path().join("Personal folders/Inbox/mbox"));
        mbox(&d.path().join("Personal folders/Inbox/Viajes/mbox"));
        mbox(&d.path().join("Personal folders/mbox"));
        fs::write(d.path().join("Personal folders/contacts"), "BEGIN:VCARD").unwrap();
        let paths: Vec<String> = scan(d.path()).unwrap().iter().map(|f| f.path.join("/")).collect();
        assert_eq!(
            paths,
            ["Personal folders", "Personal folders/Inbox", "Personal folders/Inbox/Viajes"]
        );

        let one = d.path().join("Personal folders/mbox");
        assert_eq!(scan(&one).unwrap()[0].path, ["mbox"]);
        assert!(matches!(scan(&d.path().join("no")), Err(Error::NotFound(_))));
    }

    #[test]
    fn maildir() {
        let d = tempfile::tempdir().unwrap();
        let m = d.path().join("Cuenta");
        for s in ["cur", "new", "tmp"] {
            fs::create_dir_all(m.join(s)).unwrap();
        }
        let seen = if cfg!(windows) { "cur/1.host;2,FS" } else { "cur/1.host:2,FS" };
        fs::write(m.join(seen), "Subject: a\r\n\r\nx\r\n").unwrap();
        fs::write(m.join("new/2.host"), "Subject: b\r\n\r\nx\r\n").unwrap();
        let found = scan(d.path()).unwrap();
        assert_eq!(
            found,
            [SourceFolder { path: vec!["Cuenta".into()], kind: FolderKind::Maildir(m.clone()) }]
        );
        let files = maildir_files(&m).unwrap();
        assert_eq!(files.iter().map(|(_, f)| f.as_str()).collect::<Vec<_>>(), ["FS", ""]);
    }

    #[test]
    fn maildir_flag_separators() {
        for name in ["1.host:2,FS", "1.host;2,FS", "1.host!2,FS"] {
            assert_eq!(maildir_flags(name), "FS");
        }
        assert_eq!(maildir_flags("1.host"), "");
    }

    #[test]
    fn profiles_ini() {
        let d = tempfile::tempdir().unwrap();
        let base = d.path().join(".thunderbird");
        fs::create_dir_all(base.join("abc.default-release")).unwrap();
        fs::create_dir_all(d.path().join("otro")).unwrap();
        let ini = format!(
            "[Install1234]\nDefault=abc.default-release\n\n[Profile0]\nName=default-release\nIsRelative=1\nPath=abc.default-release\n\n[Profile1]\nName=Trabajo\nIsRelative=0\nPath={}\n\n[Profile2]\nName=Borrado\nIsRelative=1\nPath=no-existe\n\n[General]\nVersion=2\n",
            d.path().join("otro").display()
        );
        fs::write(base.join("profiles.ini"), ini).unwrap();
        let p = thunderbird_profiles(d.path());
        assert_eq!(p.len(), 2);
        assert_eq!((p[0].name.as_str(), p[0].default), ("default-release", true));
        assert_eq!((p[1].name.as_str(), p[1].default), ("Trabajo", false));
        assert_eq!(p[1].path, d.path().join("otro"));
    }
}
