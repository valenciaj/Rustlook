# Plan de Rustlook

[English version](PLAN.ES.md)

Cliente libre de correo, calendario y contactos para Ubuntu, inspirado en la experiencia de Outlook.
Rust + GTK4/libadwaita, datos offline en SQLite cifrado, API REST local documentada con OpenAPI 3.2.

## Decisiones clave

| Tema | Decisión |
|---|---|
| Alcance | Correo, calendario y contactos |
| Protocolos | IMAP/SMTP, JMAP, Gmail API, Microsoft 365/Exchange (Graph) |
| UI | Nativa, GTK4 + libadwaita (`gtk4-rs`, `libadwaita-rs`) |
| Datos | SQLite cifrado con SQLCipher, offline completo, búsqueda FTS5 |
| Secretos | Contraseñas y tokens en el llavero GNOME (Secret Service, crate `oo7`) |
| Clave de la BD | Aleatoria, guardada en el llavero; nunca en disco |
| API | REST + OpenAPI 3.2 desde la Fase 1. Solo `127.0.0.1` por defecto; en red solo con token |
| Cuentas | Multicuenta con bandeja unificada e individuales (Fase 2) |
| Empaquetado | `.deb` primero; después Flatpak, RPM, AppImage, Snap y Arch |
| Licencia | GPL-3.0-or-later + licencia comercial dual del autor, con CLA |
| Idiomas | Código y documentación en inglés; traducción al castellano de la app y de los Markdown |

## Arquitectura

```
┌──────────────┐     ┌──────────────┐
│ rustlook-app │     │ rustlook-api │  (axum, OpenAPI 3.2)
│  GTK4 / adw  │     │  REST local  │
└──────┬───────┘     └──────┬───────┘
       └────────┬───────────┘
         ┌──────▼───────┐
         │ rustlook-core│  modelos, servicios, sincronización
         └──┬────────┬──┘
   ┌────────▼─┐   ┌──▼─────────────┐   ┌──────────────────┐
   │  store   │   │ mail (IMAP/SMTP)│   │ secrets (llavero)│
   │ SQLCipher│   │ Gmail, Graph…   │   │  Secret Service  │
   └──────────┘   └────────────────┘   └──────────────────┘
```

La UI y la API comparten el mismo núcleo y la misma base de datos. La sincronización corre en segundo plano (tokio) y la UI solo lee de SQLite, así todo funciona offline.

## Workspace de crates

| Crate | Función |
|---|---|
| `rustlook-core` | Modelos de dominio (cuenta, carpeta, mensaje, dirección), errores, configuración |
| `rustlook-store` | SQLite/SQLCipher, migraciones, consultas, FTS5 |
| `rustlook-secrets` | Acceso al llavero GNOME (Secret Service, crate `oo7`) |
| `rustlook-service` | Une BD y llavero: apertura con clave del llavero, alta/baja de cuentas. Lo usan app y API |
| `rustlook-mail` | Proveedores: IMAP (`async-imap`), SMTP (`lettre`), parseo MIME (`mail-parser`). Luego Gmail y Graph |
| `rustlook-sync` | Motor de sincronización incremental (UIDVALIDITY/UIDNEXT, CONDSTORE si existe) |
| `rustlook-api` | Servidor REST (axum), auth por token, `openapi/rustlook.yaml` (OpenAPI 3.2.0) |
| `rustlook-app` | Binario de escritorio GTK4/libadwaita; arranca la API si está activada |
| `rustlook-i18n` | Traducción de los textos de la interfaz (`po/es.po`) |

## Esquema SQLite (Fase 1)

Ver `crates/rustlook-store/migrations/`. Tablas principales:

- `accounts`: id, nombre, email, servidores IMAP/SMTP, puertos, seguridad, usuario. La contraseña va al llavero.
- `folders`: id, account_id, ruta, nombre, rol (`inbox`, `sent`, `drafts`, `trash`, `junk`, `archive`), `uidvalidity`, `uidnext`.
- `messages`: id, folder_id, uid, message_id, in_reply_to, asunto, remitente, fecha, flags (leído, destacado, respondido), tamaño, snippet.
- `message_addresses`: destinatarios (`to`, `cc`, `bcc`, `reply_to`).
- `message_bodies`: texto plano, HTML y MIME crudo (descarga diferida).
- `attachments`: nombre, tipo, tamaño, contenido opcional.
- `messages_fts`: tabla virtual FTS5 (asunto, remitente, destinatarios, cuerpo) mantenida con triggers.
- `api_tokens`: hash SHA-256 de tokens de la API, nombre, fecha de creación y último uso.

Fases posteriores añaden `rules`, `signatures`, `templates`, `calendars`, `events`, `address_books`, `contacts` y `dav_accounts`. Estado: las cuatro fases están hechas (PRs #1–#15).

## Fases

### Fase 1: MVP
- Una cuenta IMAP/SMTP.
- Sincronizar carpetas y mensajes, leer, marcar, mover, borrar.
- Redactar y enviar (SMTP), guardar en Enviados.
- Búsqueda FTS5.
- API REST (cuentas, carpetas, mensajes, búsqueda, envío) con OpenAPI 3.2.
- Paquete `.deb`.

Orden de PRs:
1. Plan, licencia, CLA, workspace, esquema SQLite + FTS5, esqueleto de API y app. *(hecho)*
2. Llavero + clave SQLCipher + configuración de cuenta. *(hecho)*
3. IMAP: carpetas y sincronización incremental (mensajes completos). *(hecho, con UI de lectura)*
4. SMTP: envío, respuestas y copia en Enviados. *(hecho)*
5. UI: lista de carpetas, lista de mensajes, lector, redactor, búsqueda. *(hecho)*
6. API completa + tokens + modo red. *(hecho: config.toml y `rustlook token`)*
7. Extras: HTML, adjuntos, acciones, borradores, IDLE, Preferencias y Cuentas. *(hecho)*
8. Empaquetado `.deb` y CI (Releases al etiquetar `vX.Y.Z`). *(hecho)*

### Fase 2: multicuenta y extras
Multicuenta, bandeja unificada, firmas, plantillas, notificaciones de escritorio, reglas. *(hecho, más respuesta automática)*

### Fase 3: proveedores
Gmail API y Microsoft 365/Exchange (Graph, OAuth2), respuestas automáticas.

### Fase 4: calendario y contactos
CalDAV/CardDAV, Microsoft 365 y Google.

## Seguridad de la API
- Escucha en `127.0.0.1:8765` por defecto.
- Modo red solo si se activa en la configuración, y entonces exige `Authorization: Bearer <token>` en todas las rutas salvo `/health`.
- Los tokens se guardan hasheados; comparación en tiempo constante.
- Se recomienda TLS (proxy inverso) cuando se expone en red.

## Requisitos de compilación (Ubuntu 24.04)
```
sudo apt install build-essential pkg-config libgtk-4-dev libadwaita-1-dev libwebkitgtk-6.0-dev libssl-dev
```
SQLCipher se compila incluido (`rusqlite` con `bundled-sqlcipher`).
