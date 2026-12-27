# Rustlook plan

[Versión en castellano](PLAN.ES.md)

Free mail, calendar and contacts client for Ubuntu, inspired by the Outlook experience.
Rust + GTK4/libadwaita, offline data in encrypted SQLite, local REST API documented with OpenAPI 3.2.

## Key decisions

| Topic | Decision |
|---|---|
| Scope | Mail, calendar and contacts |
| Protocols | IMAP/SMTP, JMAP, Gmail API, Microsoft 365/Exchange (Graph) |
| UI | Native, GTK4 + libadwaita (`gtk4-rs`, `libadwaita-rs`) |
| Data | SQLite encrypted with SQLCipher, fully offline, FTS5 search |
| Secrets | Passwords and tokens in the GNOME keyring (Secret Service, `oo7` crate) |
| DB key | Random, stored in the keyring; never on disk |
| API | REST + OpenAPI 3.2 from Phase 1. Only `127.0.0.1` by default; on the network only with a token |
| Accounts | Multiple accounts with unified and individual inboxes (Phase 2) |
| Packaging | `.deb` first; then Flatpak, RPM, AppImage, Snap and Arch |
| License | GPL-3.0-or-later + the author's dual commercial license, with a CLA |
| Languages | Code and documentation in English; Spanish translation of the app and the Markdown files |

## Architecture

```
┌──────────────┐     ┌──────────────┐
│ rustlook-app │     │ rustlook-api │  (axum, OpenAPI 3.2)
│  GTK4 / adw  │     │  local REST  │
└──────┬───────┘     └──────┬───────┘
       └────────┬───────────┘
         ┌──────▼───────┐
         │ rustlook-core│  models, services, sync
         └──┬────────┬──┘
   ┌────────▼─┐   ┌──▼─────────────┐   ┌──────────────────┐
   │  store   │   │ mail (IMAP/SMTP)│   │ secrets (keyring)│
   │ SQLCipher│   │ Gmail, Graph…   │   │  Secret Service  │
   └──────────┘   └────────────────┘   └──────────────────┘
```

The UI and the API share the same core and the same database. Sync runs in the background (tokio) and the UI only reads from SQLite, so everything works offline.

## Crate workspace

| Crate | Purpose |
|---|---|
| `rustlook-core` | Domain models (account, folder, message, address), errors, configuration |
| `rustlook-store` | SQLite/SQLCipher, migrations, queries, FTS5 |
| `rustlook-secrets` | Access to the GNOME keyring (Secret Service, `oo7` crate) |
| `rustlook-service` | Joins DB and keyring: opening with the keyring's key, adding/removing accounts. Used by the app and the API |
| `rustlook-mail` | Providers: IMAP (`async-imap`), SMTP (`lettre`), MIME parsing (`mail-parser`). Gmail and Graph later |
| `rustlook-sync` | Incremental sync engine (UIDVALIDITY/UIDNEXT, CONDSTORE if available) |
| `rustlook-api` | REST server (axum), token auth, `openapi/rustlook.yaml` (OpenAPI 3.2.0) |
| `rustlook-app` | GTK4/libadwaita desktop binary; starts the API if enabled |
| `rustlook-i18n` | Translation of the user-facing texts (`po/es.po`) |

## SQLite schema (Phase 1)

See `crates/rustlook-store/migrations/`. Main tables:

- `accounts`: id, name, email, IMAP/SMTP servers, ports, security, username. The password goes to the keyring.
- `folders`: id, account_id, path, name, role (`inbox`, `sent`, `drafts`, `trash`, `junk`, `archive`), `uidvalidity`, `uidnext`.
- `messages`: id, folder_id, uid, message_id, in_reply_to, subject, sender, date, flags (read, starred, answered), size, snippet.
- `message_addresses`: recipients (`to`, `cc`, `bcc`, `reply_to`).
- `message_bodies`: plain text, HTML and raw MIME (deferred download).
- `attachments`: name, type, size, optional content.
- `messages_fts`: FTS5 virtual table (subject, sender, recipients, body) maintained with triggers.
- `api_tokens`: SHA-256 hash of API tokens, name, creation and last-used dates.

Later phases add `rules`, `signatures`, `templates`, `calendars`, `events`, `address_books`, `contacts` and `dav_accounts`. Status: the four phases are done (PRs #1–#15).

## Phases

### Phase 1: MVP
- One IMAP/SMTP account.
- Sync folders and messages, read, mark, move, delete.
- Compose and send (SMTP), store in Sent.
- FTS5 search.
- REST API (accounts, folders, messages, search, sending) with OpenAPI 3.2.
- `.deb` package.

PR order:
1. Plan, license, CLA, workspace, SQLite + FTS5 schema, API and app skeleton. *(done)*
2. Keyring + SQLCipher key + account setup. *(done)*
3. IMAP: folders and incremental sync (full messages). *(done, with a reading UI)*
4. SMTP: sending, replies and copy in Sent. *(done)*
5. UI: folder list, message list, reader, composer, search. *(done)*
6. Full API + tokens + network mode. *(done: config.toml and `rustlook token`)*
7. Extras: HTML, attachments, actions, drafts, IDLE, Preferences and Accounts. *(done)*
8. `.deb` packaging and CI (Releases when tagging `vX.Y.Z`). *(done)*

### Phase 2: multiple accounts and extras
Multiple accounts, unified inbox, signatures, templates, desktop notifications, rules. *(done, plus auto-reply)*

### Phase 3: providers
Gmail API and Microsoft 365/Exchange (Graph, OAuth2), automatic replies.

### Phase 4: calendar and contacts
CalDAV/CardDAV, Microsoft 365 and Google.

## API security
- Listens on `127.0.0.1:8765` by default.
- Network mode only if enabled in the configuration, and then it requires `Authorization: Bearer <token>` on every route except `/health`.
- Tokens are stored hashed; constant-time comparison.
- TLS (reverse proxy) is recommended when exposed on the network.

## Build requirements (Ubuntu 24.04)
```
sudo apt install build-essential pkg-config libgtk-4-dev libadwaita-1-dev libwebkitgtk-6.0-dev libssl-dev
```
SQLCipher is compiled in (`rusqlite` with `bundled-sqlcipher`).
