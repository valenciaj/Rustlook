# Rustlook

Cliente de correo, calendario y contactos libre para Ubuntu, escrito en Rust con GTK4 + libadwaita.

Estado: en desarrollo (Fase 1). Ver [PLAN.md](PLAN.md).

## Instalar (Ubuntu 24.04 o posterior)

Descarga el `.deb` de [Releases](https://github.com/valenciaj/Rustlook/releases) e instálalo:

```
sudo apt install ./rustlook_0.1.0-1_amd64.deb
```

Para generarlo tú mismo:

```
sudo apt install libgtk-4-dev libadwaita-1-dev libwebkitgtk-6.0-dev libssl-dev pkg-config
cargo install cargo-deb
cargo deb -p rustlook        # deja el paquete en target/debian/
```

Para publicar una versión: sube la versión en `Cargo.toml`, añade la entrada en
`data/debian/changelog` y en el metainfo, y crea la etiqueta `vX.Y.Z` (con
`git push origin vX.Y.Z` o desde GitHub > Releases > *Draft a new release*).
La CI adjunta el `.deb` a la Release.

## Uso rápido

```
rustlook                      # abre la aplicación
rustlook token nuevo <nombre> # crea un token para la API (modo red)
rustlook token lista
rustlook token borrar <id>
rustlook config               # muestra la configuración
```

Configuración en `~/.config/rustlook/config.toml` (también desde Menú > Preferencias):

```toml
[api]
enabled = true
network = false      # true: escucha en `bind` y exige token
bind = "0.0.0.0"
port = 8765
```

La API se documenta en [`crates/rustlook-api/openapi/rustlook.yaml`](crates/rustlook-api/openapi/rustlook.yaml) (OpenAPI 3.2) y se sirve en `/openapi.yaml`.

Licencia: [GPL-3.0-or-later](LICENSE). Licencia comercial disponible: ver [LICENSING.md](LICENSING.md).
