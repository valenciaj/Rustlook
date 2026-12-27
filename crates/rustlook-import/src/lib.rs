// SPDX-License-Identifier: GPL-3.0-or-later
//! Import mail from other programs: mbox files (Thunderbird, Evolution,
//! mutt, Google Takeout...), whole Thunderbird profiles, Maildir folders
//! and Outlook PST files.
//!
//! It returns folders and messages; uploading them to an account (IMAP APPEND) is done by
//! `rustlook-service`. It also writes messages to an mbox, to export them.

pub mod mbox;
pub mod pst;
pub mod scan;

pub use mbox::{MboxMessage, MboxReader, MboxState};
use rustlook_i18n::trf;
pub use scan::{FolderKind, SourceFolder, ThunderbirdProfile};
use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{}", trf!("does not exist: {0}", .0.display()))]
    NotFound(PathBuf),
    #[error("{}", trf!("does not look like mail (mbox, Maildir or Thunderbird profile): {0}", .0.display()))]
    NotMail(PathBuf),
    #[error("{}", trf!("importing PST requires “{0}” (pst-utils package: sudo apt install pst-utils)", .0))]
    NoReadpst(String),
    #[error("{}", trf!("readpst could not read the PST: {0}", .0))]
    Pst(String),
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

/// What is imported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    /// An mbox file or a directory with mbox/Maildir.
    Mbox,
    /// A Thunderbird profile (its directory).
    Thunderbird,
    /// An Outlook PST or OST file.
    Pst,
}

/// Messages of a source folder.
pub fn messages(
    folder: &SourceFolder,
) -> Result<Box<dyn Iterator<Item = Result<MboxMessage>> + Send>> {
    Ok(match &folder.kind {
        FolderKind::Mbox(p) => Box::new(MboxReader::open(p)?),
        FolderKind::Maildir(p) => Box::new(
            scan::maildir_files(p)?
                .into_iter()
                .map(|(f, flags)| Ok(mbox::single_message(&std::fs::read(f)?, &flags))),
        ),
    })
}

/// Source folders already read. If they come from a PST, keeps the temporary conversion
/// directory while they are in use.
pub struct Source {
    pub folders: Vec<SourceFolder>,
    _tmp: Option<tempfile::TempDir>,
}

/// Opens the source: finds its folders (and converts the PST with `readpst`).
pub fn open(kind: SourceKind, path: &std::path::Path, readpst: &str) -> Result<Source> {
    match kind {
        SourceKind::Mbox => Ok(Source { folders: scan::scan(path)?, _tmp: None }),
        SourceKind::Thunderbird => {
            Ok(Source { folders: scan::scan_thunderbird_profile(path)?, _tmp: None })
        }
        SourceKind::Pst => {
            let tmp = tempfile::Builder::new().prefix("rustlook-pst-").tempdir()?;
            pst::convert(readpst, path, tmp.path())?;
            let mut folders = scan::scan(tmp.path())?;
            // readpst uses the PST's internal name as the first level ("Personal folders",
            // "Carpetas personales"...): it is redundant.
            if !folders.is_empty() && folders.iter().all(|f| f.path.len() > 1) {
                let first = folders[0].path[0].clone();
                if folders.iter().all(|f| f.path[0] == first) {
                    for f in &mut folders {
                        f.path.remove(0);
                    }
                }
            }
            Ok(Source { folders, _tmp: Some(tmp) })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    /// The fake `readpst` is a shell script.
    #[cfg(unix)]
    #[test]
    fn pst_with_fake_readpst() {
        let d = tempfile::tempdir().unwrap();
        let fake = d.path().join("readpst");
        // Mimics "readpst -q -r -b -o DIR FILE".
        std::fs::write(
            &fake,
            "#!/bin/sh\nout=$5\nmkdir -p \"$out/Personal folders/Inbox\" \"$out/Personal folders/Sent Items\"\n\
             printf 'From \"a@b\" Mon Jan  2 10:00:00 2023\\nStatus: RO\\nSubject: uno\\n\\nhola\\n\\nFrom \"a@b\" Mon Jan  2 11:00:00 2023\\nSubject: dos\\n\\nadios\\n' > \"$out/Personal folders/Inbox/mbox\"\n\
             printf 'From \"a@b\" Mon Jan  2 12:00:00 2023\\nSubject: tres\\n\\nx\\n' > \"$out/Personal folders/Sent Items/mbox\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let pst = d.path().join("outlook.pst");
        std::fs::write(&pst, "!BDN").unwrap();
        let src = open(SourceKind::Pst, &pst, fake.to_str().unwrap()).unwrap();
        let paths: Vec<String> = src.folders.iter().map(|f| f.path.join("/")).collect();
        assert_eq!(paths, ["Inbox", "Sent Items"]);
        let inbox: Vec<_> = messages(&src.folders[0]).unwrap().collect::<Result<_>>().unwrap();
        assert_eq!(inbox.len(), 2);
        assert!(inbox[0].seen && !inbox[1].seen);

        assert!(matches!(
            open(SourceKind::Pst, &pst, "/no/existe/readpst"),
            Err(Error::NoReadpst(_))
        ));
    }

    /// Real PST: `RUSTLOOK_TEST_PST=/path/to.pst cargo test -p rustlook-import -- --ignored`
    #[test]
    #[ignore]
    fn real_pst() {
        let pst = std::env::var("RUSTLOOK_TEST_PST").expect("RUSTLOOK_TEST_PST");
        let src = open(SourceKind::Pst, std::path::Path::new(&pst), "readpst").unwrap();
        let mut total = 0;
        for f in &src.folders {
            let n = messages(f).unwrap().filter(|m| m.is_ok()).count();
            eprintln!("{}: {n}", f.path.join("/"));
            total += n;
        }
        assert!(total > 0);
    }
}
