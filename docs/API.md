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
# {"status":"ok","version":"0.6.1"}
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
| 502 | The mail, calendar, storage or translation server failed |

- Lists of messages take `limit` (up to 500) and, by folder, `offset`.

## What it covers

| Area | Paths (under `/v1`) |
|---|---|
| Settings, tokens, backups | `/settings`, `/tokens`, `/backups` |
| Accounts | `/accounts`, `/oauth/sign-in`, and by account: `/sync`, `/aliases`, `/signature`, `/signatures`, `/autoreply`, `/crypto` |
| Folders, counts | `/accounts/{id}/folders`, `/folders/{id}`, `/unread`, `/unified/{role}/messages` |
| Reading | `/folders/{id}/messages`, `/folders/{id}/threads`, `/search`, `/messages/{id}`, and by message: `/body`, `/attachments`, `/source`, `/opened`, `/thread`, `/phishing`, `/receipts`, `/language`, `/translation` |
| Organising | `/messages/batch`, `/messages/{id}/flags`, `/move`, `/archive`, `/spam`, `/labels`, `/snooze`, `/unsubscribe`; `/labels`, `/virtual-folders`, `/rules`, `/notification-rules`, `/archive`, `/spam` |
| Writing | `/messages/{id}/reply`, `/forward`, `/draft`; `/accounts/{id}/send`, `/drafts`, `/scheduled`, `/senders`, `/check-message`; `/mailto`, `/templates`, `/text-blocks`, `/spelling`, `/follow-ups` |
| Encryption | `/crypto/keys` |
| Calendar | `/calendars`, `/calendars/{id}/ics`, `/agenda`, `/events`, `/events/{id}/meeting`, `/messages/{id}/invitation`, `/dav-accounts`, `/sync-conflicts` |
| Tasks, notes, contacts | `/tasks`, `/notes`, `/note-groups`, `/task-lists`, `/address-books`, `/address-books/{id}/vcf`, `/contacts`, `/contacts/{id}/photo`, `/contacts/duplicates`, `/contacts/merge`, `/contact-categories`, `/contact-groups` |
| News | `/feeds`, `/feed-items` |
| Translation keys | `/translation`, `/translation/keys` |
| Attachments in S3 | `/storage`, `/shared-files` |
| Sync between devices | `/device-sync` |
| Importing and exporting mail | `/import`, `/export` |
| Webhooks | `/webhooks` |

Only in the application, because they need its window: printing and saving as PDF, showing
notifications and choosing Rustlook as the default mail program.

For safety, some things can only be done on the computer itself: creating tokens, changing the `api`
settings, choosing the program that converts PST files (`import.readpst`) or the folder of the
backups (`backup.folder`), restoring a backup and setting up the sync between devices
(`device_sync`, and its code).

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

## Webhooks

Instead of asking the API again and again, Rustlook can tell you: when something happens it sends a
`POST` with a JSON to the addresses you choose, in the background. Set them up in *Preferences >
REST API > Webhooks* or with `/webhooks`:

```sh
curl "$API/v1/webhooks" -H 'Content-Type: application/json' -d '{
  "url": "https://example.com/hook", "events": ["mail.received", "task.completed"],
  "accounts": {"mail": [1]}, "detail": "summary"}'
```

What arrives:

```json
{
  "type": "mail.received",
  "timestamp": "2027-01-14T09:00:00.000Z",
  "account": {"kind": "mail", "id": 1, "email": "ana@example.com"},
  "data": {"id": 42, "subject": "Hello", "from": {"name": "Bea", "email": "bea@example.org"}, "…": "…"}
}
```

`detail` decides how much is told. Each level adds to the previous one, and what has no value is left
out:

| Event | `minimal` (default) | `summary` | `full` |
|---|---|---|---|
| `mail.received`, `mail.updated`, `mail.returned` | `id`, `folder_id`, `message_id`, `date`, `flags` | `subject`, `from`, `to`, `cc`, `attachments` | `text` |
| `mail.sent` | `message_id`, `date` | `subject`, `from`, `to`, `cc`, `attachments` | `text` |
| `mail.send_failed` |  | `subject`, `to`, `cc`, `error` |  |
| `mail.no_reply` | `message_id`, `sent_at`, `due_at` | `subject`, `to` |  |
| `event.created`, `.updated`, `.deleted`, `.reminder` | `id`, `calendar_id`, `uid` | `summary`, `start`, `end`, `all_day`, `location`, `rrule` | `description` |
| `task.created`, `.updated`, `.completed`, `.deleted`, `.due` | `id`, `calendar_id`, `uid` | `summary`, `due`, `all_day`, `priority`, `status`, `percent`, `completed` | `description` |
| `contact.created`, `.updated`, `.deleted` | `id`, `address_book_id`, `uid` | `full_name`, `emails`, `organization` | `phones`, `notes` |
| `news.received` | `id`, `feed_id`, `published` | `title`, `link`, `author`, `feed` | `content` |
| `account.added`, `account.removed` | `id` | `email`, `display_name` |  |
| `sync.failed`, `sync.recovered` |  | `error` |  |
| `app.started`, `app.stopped` | `version` |  |  |

- `mail.received` is new mail in the inbox, junk aside, including messages moved back to it.
  `mail.updated` is a message read, starred or answered; `mail.returned`, one that was snoozed;
  `mail.no_reply`, a follow-up reminder. Auto-replies do not cause `mail.sent`.
- `event.reminder` and `task.due` come at the time of the notice. `event.reminder` needs the event
  notices of Preferences, and also has `start` in `minimal`; `task.due` has `due`.
- `sync.failed` comes when an account stops syncing, not on every failure.
- The first sync of an account and the first check of a feed do not cause events, nor does
  deleting a whole calendar or account cause one for each thing it had.
- With `accounts`, what is kept only on this computer, such as the local calendar, is not sent.
  Without it (or `null`), everything is.

They follow [Standard Webhooks](https://www.standardwebhooks.com), which has libraries to check the
signature (`webhook-signature`) with the key returned on creation, also in Preferences. Any 2xx answer
is a success. Otherwise it is tried again after 1, 5 and 30 minutes, 2 and 5 hours, and twice after 10
hours, and then discarded; nothing waits for more than 3 days. An event may arrive twice: compare
`webhook-id`. Answer 410 to turn the webhook off. `/webhooks/{id}/test` sends a test.

Addresses must be `https://`; `http://` only works inside the local network. Webhooks are sent while
Rustlook is open; the rest goes out when it opens again. Revoking a token turns off the webhooks
that were created or changed with it.

## Changing the API

The document is written by hand, and the tests keep it up to date: they fail if a route, a status or
a field is in the code and not in the document, or if a setting or its default value differs. Every
request made in the tests of `rustlook-api` is checked, so a new route needs a test that uses it.
