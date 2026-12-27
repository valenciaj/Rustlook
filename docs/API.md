# REST API

[Versión en castellano](API.ES.md)

Almost everything Rustlook does with your mail, calendars, contacts, tasks, notes and news can be
done from other programs. This is a guide to get started. The full reference, with every field, is
[`crates/rustlook-api/openapi/rustlook.yaml`](../crates/rustlook-api/openapi/rustlook.yaml)
(OpenAPI 3.2), also served at `/openapi.yaml`.

## Getting started

The API runs while Rustlook is open, at `http://127.0.0.1:8765`:

```sh
curl http://127.0.0.1:8765/health
# {"status":"ok","version":"0.4.0"}
curl http://127.0.0.1:8765/v1/accounts
```

By default it can only be reached from this computer and asks for no token. To use it from others,
turn on *Preferences > REST API > Network access* and create a token there, or with
`rustlook token new <name>`:

```sh
curl -H "Authorization: Bearer rl_…" http://192.168.1.10:8765/v1/accounts
```

Without a token, requests made by web pages and browser extensions are rejected, and so are those
that reach the computer by a name other than `localhost`, `127.0.0.1` or `[::1]`. If you need one of
them, for example behind a proxy, send a token.

It is plain HTTP: outside a network you trust, put it behind a VPN or an HTTPS proxy.

## Conventions

- Bodies are JSON, dates are RFC 3339 (`2027-01-14T09:00:00Z`) and files go in base64.
- Errors are always `{"error": "…"}`:

| Status | Meaning |
|---|---|
| 400 | Malformed JSON, missing fields or a parameter that cannot be read |
| 401 | The token is missing or invalid (network access only) |
| 403 | Without a token, it comes from a web page or uses another host name (local access only) |
| 404 | It does not exist |
| 409 | It already exists |
| 422 | It is understood but cannot be done |
| 502 | The mail, calendar or storage server failed |

- Lists of messages take `limit` (up to 500) and, by folder, `offset`.

## What it covers

| Area | Paths (under `/v1`) |
|---|---|
| Settings, tokens, backups | `/settings`, `/tokens`, `/backups` |
| Accounts | `/accounts`, `/oauth/sign-in`, and by account: `/sync`, `/aliases`, `/signature`, `/autoreply`, `/crypto` |
| Folders, counts | `/accounts/{id}/folders`, `/folders/{id}`, `/unread`, `/unified/{role}/messages` |
| Reading | `/folders/{id}/messages`, `/folders/{id}/threads`, `/search`, `/messages/{id}`, and by message: `/body`, `/attachments`, `/source`, `/opened`, `/thread`, `/phishing`, `/receipts` |
| Organising | `/messages/batch`, `/messages/{id}/flags`, `/move`, `/archive`, `/spam`, `/labels`, `/snooze`, `/unsubscribe`; `/labels`, `/virtual-folders`, `/rules`, `/notification-rules`, `/archive`, `/spam` |
| Writing | `/messages/{id}/reply`, `/forward`, `/draft`; `/accounts/{id}/send`, `/drafts`, `/scheduled`, `/senders`, `/check-message`; `/mailto`, `/templates`, `/spelling`, `/follow-ups` |
| Encryption | `/crypto/keys` |
| Calendar | `/calendars`, `/calendars/{id}/ics`, `/agenda`, `/events`, `/events/{id}/meeting`, `/messages/{id}/invitation`, `/dav-accounts`, `/sync-conflicts` |
| Tasks, notes, contacts | `/tasks`, `/notes`, `/note-groups`, `/task-lists`, `/address-books`, `/address-books/{id}/vcf`, `/contacts`, `/contacts/{id}/photo`, `/contacts/duplicates`, `/contacts/merge`, `/contact-categories`, `/contact-groups` |
| News | `/feeds`, `/feed-items` |
| Attachments in S3 | `/storage`, `/shared-files` |
| Importing and exporting mail | `/import`, `/export` |

Only in the application, because they need its window: printing and saving as PDF, showing
notifications and choosing Rustlook as the default mail program.

For safety, some things can only be done on the computer itself: creating tokens, changing the `api`
settings, choosing the program that converts PST files (`import.readpst`) or the folder of the
backups (`backup.folder`), and restoring a backup.

## Examples

With `API=http://127.0.0.1:8765`.

Latest unread messages, from every account:

```sh
curl "$API/v1/unified/inbox/messages?limit=20" | jq '.[] | select(.flags.seen | not) | .subject'
```

Send a message:

```sh
curl "$API/v1/accounts/1/send" -H 'Content-Type: application/json' -d '{
  "to": [{"name": "Ana", "email": "ana@example.com"}],
  "subject": "Hello", "body_text": "Sent with the API"}'
```

Reply to message 42. `reply` prepares the recipients, the subject and the quoted text; you add
yours and send it:

```sh
curl "$API/v1/messages/42/reply" \
  | jq '.message | .body_text = "Agreed, thanks.\n" + .body_text' \
  | curl "$API/v1/accounts/1/send" -H 'Content-Type: application/json' -d @-
```

With `reply?html=true` (and `forward?html=true`) there is also a `body_html` that keeps the
formatting of the original. Add your text there too, right after `<body>`.

Archive several messages at once:

```sh
curl "$API/v1/messages/batch" -H 'Content-Type: application/json' \
  -d '{"action": "archive", "ids": [42, 43, 44]}'
```

Change a setting (only what you send changes; `null` restores the default value):

```sh
curl -X PATCH "$API/v1/settings" -H 'Content-Type: application/json' \
  -d '{"mail": {"sync_minutes": 10}}'
```

Add a Google account. Open the `url` of the answer in a browser on the same computer and ask again
until `status` is `done`:

```sh
curl "$API/v1/oauth/sign-in" -H 'Content-Type: application/json' \
  -d '{"provider": "google", "email": "you@gmail.com"}'
curl "$API/v1/oauth/sign-in"
```

## Changing the API

The document is written by hand, and the tests keep it up to date: they fail if a route, a status or
a field is in the code and not in the document, or if a setting or its default value differs. Every
request made in the tests of `rustlook-api` is checked, so a new route needs a test that uses it.
