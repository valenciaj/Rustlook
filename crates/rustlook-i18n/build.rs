// SPDX-License-Identifier: GPL-3.0-or-later
//! Lists the catalogues in `po/`, so that adding a language is just adding its file.

use std::fmt::Write;
use std::path::{Path, PathBuf};

#[path = "src/po.rs"]
mod po;

/// A language is offered from this percentage of translated texts on: with less, the
/// application would be mostly in English for whoever has that language in the system.
const MINIMUM: usize = 70;

/// Builds in every catalogue, to try out one that has just been started.
const ALL: &str = "RUSTLOOK_ALL_LANGUAGES";

fn main() {
    println!("cargo:rerun-if-changed=po");
    println!("cargo:rerun-if-changed=src/po.rs");
    println!("cargo:rerun-if-env-changed={ALL}");
    let all = std::env::var_os(ALL).is_some();
    let dir = Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("po");
    let read = |path: &Path| po::parse_po(&std::fs::read_to_string(path).unwrap());

    // The Spanish catalogue is always complete: a test checks it.
    let complete = read(&dir.join("es.po"));
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|e| e == "po"))
        .collect();
    files.sort();

    let mut code = String::from("const CATALOGUES: &[(&str, &str)] = &[\n");
    for path in files {
        println!("cargo:rerun-if-changed={}", path.display());
        let language = path.file_stem().unwrap().to_str().unwrap();
        let done = read(&path).keys().filter(|key| complete.contains_key(*key)).count();
        if all || done * 100 >= complete.len() * MINIMUM {
            writeln!(code, "    ({language:?}, include_str!({:?})),", path.to_str().unwrap())
                .unwrap();
        } else {
            let percentage = done * 100 / complete.len();
            println!(
                "cargo:warning={language}.po is left out: {percentage}% translated, \
                 {MINIMUM}% needed ({ALL}=1 includes it)"
            );
        }
    }
    code.push_str("];\n");
    let out = std::env::var_os("OUT_DIR").unwrap();
    std::fs::write(Path::new(&out).join("catalogues.rs"), code).unwrap();
}
