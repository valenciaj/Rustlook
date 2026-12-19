// SPDX-License-Identifier: GPL-3.0-or-later
//! Importar correo de otros programas: ficheros mbox (Thunderbird, Evolution,
//! mutt, Google Takeout...), perfiles enteros de Thunderbird, carpetas Maildir
//! y ficheros PST de Outlook.
//!
//! Este crate solo lee: devuelve carpetas y mensajes. Subirlos a una cuenta
//! (IMAP APPEND) lo hace `rustlook-service`.

pub mod mbox;
pub mod pst;
pub mod scan;

pub use mbox::{MboxMessage, MboxReader};
pub use scan::{FolderKind, SourceFolder, ThunderbirdProfile};
use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("no existe: {0}")]
    NotFound(PathBuf),
    #[error("no parece correo (mbox, Maildir o perfil de Thunderbird): {0}")]
    NotMail(PathBuf),
    #[error("para importar PST hace falta «{0}» (paquete pst-utils: sudo apt install pst-utils)")]
    NoReadpst(String),
    #[error("readpst no pudo leer el PST: {0}")]
    Pst(String),
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Qué se importa.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    /// Un fichero mbox o un directorio con mbox/Maildir.
    Mbox,
    /// Un perfil de Thunderbird (su directorio).
    Thunderbird,
    /// Un fichero PST u OST de Outlook.
    Pst,
}

/// Mensajes de una carpeta de origen.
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

/// Carpetas de origen ya leídas. Si vienen de un PST, guarda el directorio
/// temporal de la conversión mientras se usan.
pub struct Source {
    pub folders: Vec<SourceFolder>,
    _tmp: Option<tempfile::TempDir>,
}

/// Abre el origen: busca sus carpetas (y convierte el PST con `readpst`).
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
            // readpst pone el nombre interno del PST como primer nivel
            // («Personal folders», «Carpetas personales»...): sobra.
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
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn pst_with_fake_readpst() {
        let d = tempfile::tempdir().unwrap();
        let fake = d.path().join("readpst");
        // Imita «readpst -q -r -b -o DIR FICHERO».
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

    /// PST real: `RUSTLOOK_TEST_PST=/ruta/al.pst cargo test -p rustlook-import -- --ignored`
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
