// SPDX-License-Identifier: GPL-3.0-or-later
//! Paths of `Rustlook.app`: GTK's data and image loaders are inside the bundle.

use std::path::Path;

/// Points GTK at the bundle's resources. Without a bundle (`cargo run`) it does nothing.
///
/// Call it at the start of `main`, before there are other threads.
pub fn init() {
    let Some(resources) = std::env::current_exe().ok().and_then(|exe| resources_of(&exe)) else {
        return;
    };
    // SAFETY: called at the start of `main`, when no other thread can be reading the
    // environment.
    unsafe {
        std::env::set_var("XDG_DATA_DIRS", resources.join("share"));
        std::env::set_var("GSETTINGS_SCHEMA_DIR", resources.join("share/glib-2.0/schemas"));
        std::env::set_var("GDK_PIXBUF_MODULE_FILE", resources.join("loaders.cache"));
    }
}

/// `X.app/Contents/Resources` for `X.app/Contents/MacOS/rustlook`.
fn resources_of(exe: &Path) -> Option<std::path::PathBuf> {
    let contents = exe.canonicalize().ok()?.parent()?.parent()?.to_path_buf();
    let resources = contents.join("Resources");
    (contents.file_name()? == "Contents" && resources.is_dir()).then_some(resources)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_resources_only_in_a_bundle() {
        let dir = std::env::temp_dir().join(format!("rustlook-bundle-{}", std::process::id()));
        let contents = dir.join("Rustlook.app/Contents");
        std::fs::create_dir_all(contents.join("MacOS")).unwrap();
        std::fs::create_dir_all(contents.join("Resources")).unwrap();
        std::fs::write(contents.join("MacOS/rustlook"), "").unwrap();
        std::fs::write(dir.join("rustlook"), "").unwrap();
        let found = resources_of(&contents.join("MacOS/rustlook")).unwrap();
        assert!(found.ends_with("Rustlook.app/Contents/Resources"));
        assert_eq!(resources_of(&dir.join("rustlook")), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
