// SPDX-License-Identifier: GPL-3.0-or-later
//! Órdenes de terminal: gestión de tokens de la API.

use crate::{RUNTIME, open_service};

const HELP: &str = "\
Uso: rustlook [orden]

Sin orden abre la aplicación.

Órdenes:
  token nuevo <nombre>   Crea un token para la API y lo muestra una sola vez
  token lista            Lista los tokens
  token borrar <id>      Revoca un token
  config                 Muestra la ruta y el contenido de la configuración
  ayuda                  Muestra esta ayuda
";

/// Ejecuta una orden si la hay. Devuelve `None` si hay que abrir la interfaz.
pub fn run(args: &[String]) -> Option<i32> {
    let words: Vec<&str> = args.iter().skip(1).map(String::as_str).collect();
    let result = match words.as_slice() {
        [] => return None,
        // Opciones de GTK/GApplication: dejar que las procese GTK.
        [first, ..] if first.starts_with('-') && !matches!(*first, "-h" | "--help") => return None,
        ["ayuda"] | ["help"] | ["-h"] | ["--help"] => {
            print!("{HELP}");
            Ok(())
        }
        ["config"] => show_config(),
        ["token", "nuevo", name] => token_new(name),
        ["token", "lista"] => token_list(),
        ["token", "borrar", id] => match id.parse() {
            Ok(id) => token_delete(id),
            Err(_) => Err(format!("id no válido: {id}")),
        },
        _ => Err(format!("orden desconocida\n\n{HELP}")),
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
    eprintln!("Guárdalo ahora: no se volverá a mostrar.");
    Ok(())
}

fn token_list() -> Result<(), String> {
    let svc = RUNTIME.block_on(open_service())?;
    let list = svc.store().api_tokens().map_err(|e| e.to_string())?;
    if list.is_empty() {
        println!("No hay tokens.");
    }
    for t in list {
        println!(
            "{}\t{}\tcreado {}\túltimo uso {}",
            t.id,
            t.name,
            t.created_at,
            t.last_used_at.as_deref().unwrap_or("nunca")
        );
    }
    Ok(())
}

fn token_delete(id: i64) -> Result<(), String> {
    let svc = RUNTIME.block_on(open_service())?;
    svc.store().delete_api_token(id).map_err(|e| e.to_string())?;
    println!("Token {id} revocado.");
    Ok(())
}
