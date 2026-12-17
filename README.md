# Rustlook

Cliente de correo, calendario y contactos libre para Ubuntu, escrito en Rust con GTK4 + libadwaita.

Estado: en desarrollo (Fase 1). Ver [PLAN.md](PLAN.md).

## Uso rápido

```
rustlook                      # abre la aplicación
rustlook token nuevo <nombre> # crea un token para la API (modo red)
rustlook token lista
rustlook token borrar <id>
rustlook config               # muestra la configuración
```

Configuración en `~/.config/rustlook/config.toml`:

```toml
[api]
enabled = true
network = false      # true: escucha en `bind` y exige token
bind = "0.0.0.0"
port = 8765
```

La API se documenta en [`crates/rustlook-api/openapi/rustlook.yaml`](crates/rustlook-api/openapi/rustlook.yaml) (OpenAPI 3.2) y se sirve en `/openapi.yaml`.

Licencia: [GPL-3.0-or-later](LICENSE). Licencia comercial disponible: ver [LICENSING.md](LICENSING.md).
