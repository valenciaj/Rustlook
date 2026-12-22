// SPDX-License-Identifier: GPL-3.0-or-later
//! Terminal commands: API tokens and importing mail.

use crate::{RUNTIME, open_service};
use rustlook_i18n::{msg, tr, trf};

const HELP: &str = msg!(
    "\
Usage: rustlook [command]

Without a command, opens the application.

Commands:
  token new <name>       Create a token for the API and show it only once
  token list             List the tokens
  token delete <id>      Revoke a token
  config                 Show the path and contents of the configuration
  import <type> <path> <account>
                         Import mail into the account (its address). Type:
                         mbox (file or folder), thunderbird (profile) or
                         pst (Outlook, needs readpst: pst-utils package)
  help                   Show this help
"
);

/// Runs a command if there is one. Returns `None` if the interface must be opened.
pub fn run(args: &[String]) -> Option<i32> {
    let words: Vec<&str> = args.iter().skip(1).map(String::as_str).collect();
    let result = match words.as_slice() {
        [] => return None,
        // The Spanish command names still work: versions up to 0.1.0 only had those.
        // GTK/GApplication options: let GTK process them.
        [first, ..] if first.starts_with('-') && !matches!(*first, "-h" | "--help") => return None,
        ["help"] | ["ayuda"] | ["-h"] | ["--help"] => {
            print!("{}", tr(HELP));
            Ok(())
        }
        ["config"] => show_config(),
        ["import" | "importar", kind, path, account] => import(kind, path, account),
        ["token", "new" | "nuevo", name] => token_new(name),
        ["token", "list" | "lista"] => token_list(),
        ["token", "delete" | "borrar", id] => match id.parse() {
            Ok(id) => token_delete(id),
            Err(_) => Err(trf!("invalid id: {id}", id = id)),
        },
        _ => Err(format!("{}\n\n{}", tr("unknown command"), tr(HELP))),
    };
    Some(match result {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("rustlook: {e}");
            1
        }
    })
}

fn show_config() -> Result<(), String> {
    let path = rustlook_service::config::default_config_path().map_err(|e| e.to_string())?;
    let c = rustlook_service::config::load(&path).map_err(|e| e.to_string())?;
    println!("# {}\n{}", path.display(), toml_string(&c));
    Ok(())
}

fn toml_string(c: &rustlook_core::config::Config) -> String {
    format!(
        "[api]\nenabled = {}\nnetwork = {}\nbind = \"{}\"\nport = {}",
        c.api.enabled, c.api.network, c.api.bind, c.api.port
    )
}

fn token_new(name: &str) -> Result<(), String> {
    let svc = RUNTIME.block_on(open_service())?;
    let token = svc.create_api_token(name).map_err(|e| e.to_string())?;
    println!("{token}");
    eprintln!("{}", trf!("Save it now: it will not be shown again."));
    Ok(())
}

fn token_list() -> Result<(), String> {
    let svc = RUNTIME.block_on(open_service())?;
    let list = svc.store().api_tokens().map_err(|e| e.to_string())?;
    if list.is_empty() {
        println!("{}", trf!("There are no tokens."));
    }
    for t in list {
        println!(
            "{}",
            trf!(
                "{}\t{}\tcreated {}\tlast used {}",
                t.id,
                t.name,
                t.created_at,
                t.last_used_at.as_deref().unwrap_or(tr("never"))
            )
        );
    }
    Ok(())
}

fn token_delete(id: i64) -> Result<(), String> {
    let svc = RUNTIME.block_on(open_service())?;
    svc.store().delete_api_token(id).map_err(|e| e.to_string())?;
    println!("{}", trf!("Token {id} revoked.", id = id));
    Ok(())
}

fn import(kind: &str, path: &str, account: &str) -> Result<(), String> {
    use rustlook_service::import::SourceKind;
    let kind = match kind {
        "mbox" => SourceKind::Mbox,
        "thunderbird" => SourceKind::Thunderbird,
        "pst" => SourceKind::Pst,
        other => {
            return Err(trf!("unknown type: {other} (mbox, thunderbird or pst)", other = other));
        }
    };
    let svc = RUNTIME.block_on(open_service())?;
    let config = rustlook_service::config::default_config_path()
        .and_then(|p| rustlook_service::config::load(&p))
        .map_err(|e| e.to_string())?;
    svc.set_settings(&config);
    let acc = svc
        .store()
        .accounts()
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|a| a.email.eq_ignore_ascii_case(account))
        .ok_or_else(|| trf!("there is no account {account}", account = account))?;
    let path = std::path::PathBuf::from(path);
    let progress = |p: rustlook_service::import::ImportProgress| {
        if !p.folder.is_empty() {
            eprint!(
                "\r\x1b[K[{}/{}] {}",
                p.folder_index,
                p.folder_count,
                trf!("{folder} · {n} messages", folder = p.folder, n = p.messages)
            );
        }
    };
    let r = RUNTIME
        .block_on(svc.import_mail(acc.id, kind, &path, &progress))
        .map_err(|e| e.to_string());
    eprintln!();
    let r = r?;
    println!(
        "{}",
        trf!(
            "Imported {} messages into {} folders ({} already there, {} deleted, {} failed).",
            r.imported,
            r.folders,
            r.duplicates,
            r.deleted,
            r.failed
        )
    );
    for f in &r.skipped_folders {
        eprintln!("{}", trf!("Incomplete folder: {f}", f = f));
    }
    Ok(())
}
