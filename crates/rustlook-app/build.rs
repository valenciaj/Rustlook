// SPDX-License-Identifier: GPL-3.0-or-later
//! Puts the icon and the version in the Windows program. Does nothing elsewhere.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../../data/windows/rustlook.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("../../data/windows/rustlook.ico")
            .set("ProductName", "Rustlook")
            .set("FileDescription", "Rustlook")
            .compile()
            .expect("could not add the Windows resources");
    }
}
