// SPDX-License-Identifier: GPL-3.0-or-later
//! Makes the list of dangerous sites that Rustlook downloads:
//! `cargo run -p rustlook-phishing --example build_list -- <pages> <sites> <file>`

use rustlook_phishing::DangerousList;

/// Fewer than this means that something went wrong with the sources.
const MIN: usize = 10_000;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [pages, sites, file] = &args[..] else { return Err("which files?".into()) };
    let read = |f: &str| std::fs::read(f).map(|b| String::from_utf8_lossy(&b).into_owned());
    let (pages, sites) = (read(pages)?, read(sites)?);
    let list = DangerousList::build(pages.lines(), sites.lines());
    println!(
        "{} pages, {} sites: {} entries",
        pages.lines().count(),
        sites.lines().count(),
        list.len()
    );
    if list.len() < MIN {
        return Err("the list is too short".into());
    }
    // Mistakes in the sources that would mark a lot of good mail.
    for good in [
        "https://www.google.com/",
        "https://github.com/",
        "https://www.paypal.com/",
        "https://www.boe.es/",
    ] {
        if list.contains(&good.parse()?) {
            return Err(format!("{good} is in the list").into());
        }
    }
    std::fs::write(file, list.as_bytes())?;
    Ok(())
}
