# Rustlook

[![CI status](https://github.com/valenciaj/Rustlook/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/valenciaj/Rustlook/actions/workflows/ci.yml)
[![Latest version](https://img.shields.io/github/v/release/valenciaj/Rustlook?label=version)](https://github.com/valenciaj/Rustlook/releases/latest)
[![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue)](LICENSE)

[Versión en castellano](README.ES.md)

Free mail, calendar and contacts client for Linux, Windows and macOS, written in Rust with GTK4 + libadwaita.

Status: the four phases of the [plan](PLAN.md) are done.

![Mail view: folders and labels, message list and an open message](docs/screenshots/mail-en.png)

| Calendar | Tasks | Dark theme |
|---|---|---|
| <img src="docs/screenshots/calendar-en.png" alt="Calendar with the agenda for the coming days" width="260"> | <img src="docs/screenshots/tasks-en.png" alt="Task list with due dates and priority" width="260"> | <img src="docs/screenshots/dark-en.png" alt="Mail view with the dark theme" width="260"> |

## Contents

- [What it does](#what-it-does): [Reading and finding mail](#reading-and-finding-mail) · [Writing and sending](#writing-and-sending) · [Organising the inbox](#organising-the-inbox) · [Security and privacy](#security-and-privacy) · [Calendar, contacts, tasks and news](#calendar-contacts-tasks-and-news) · [The application](#the-application)
- [Install on Linux](#install-on-linux)
- [macOS (experimental)](#macos-experimental)
- [Windows (experimental)](#windows-experimental)
- [Quick start](#quick-start)
- [Guide](#guide): [Calendars and contacts](#calendars-and-contacts) · [Junk mail](#junk-mail) · [Tasks](#tasks) · [Several messages at once](#several-messages-at-once) · [Archive](#archive) · [News (RSS and Atom)](#news-rss-and-atom) · [Keyboard shortcuts](#keyboard-shortcuts) · [Signing and encrypting (OpenPGP and S/MIME)](#signing-and-encrypting-openpgp-and-smime) · [Conversations](#conversations) · [Labels and virtual folders](#labels-and-virtual-folders) · [Importing from Thunderbird and Outlook](#importing-from-thunderbird-and-outlook) · [Send later and follow-up](#send-later-and-follow-up) · [Snoozing messages](#snoozing-messages) · [Opening attachments](#opening-attachments) · [Drag and drop](#drag-and-drop) · [S3 storage for attachments and links](#s3-storage-for-attachments-and-links) · [Google and Microsoft accounts](#google-and-microsoft-accounts)

## What it does

### Reading and finding mail

- **Accounts**: several IMAP/SMTP, Gmail and Outlook/Microsoft 365 accounts (OAuth, without
  storing the password), with a unified inbox.
- **Sync**: incremental, every few minutes, with a button and with instant new mail (IDLE).
- **Conversations**: list grouped by threads, with a nested view of the replies, yours included.
- **Search**: local, in the full text of all your mail. `from:`, `to:`, `subject:` and
  `body:` narrow it down.
- **HTML mail** without JavaScript or remote content; loading remote images is up to you.
- **Attachments** open with a double click in your default program, with a warning for dangerous
  files, or are saved.
- **Print** messages or save them as PDF.

| Conversations | Search |
|---|---|
| <img src="docs/screenshots/conversation-en.png" alt="A conversation of four messages, expanded in the list and in the reader" width="390"> | <img src="docs/screenshots/search-en.png" alt="Search results and the message found" width="390"> |

### Writing and sending

- **Reply** (to the Reply-To address if there is one), reply to all and forward with attachments.
- **Formatting**: bold, italic, underline, strikethrough, lists, links and embedded images; or plain
  text.
- **Spelling checker** while you write, with several languages at once and your own dictionary.
- **Recipients** completed from your contacts, with Cc and Bcc.
- **Drafts** saved automatically, **signatures** per account and **templates**.
- **Aliases**: several sender addresses per account; replies go out from the one that was written to.
- **Send later**, at the time you choose, and **undo send** for a few seconds.
- **Follow-up**: "remind me if nobody replies" in the days you choose.
- **Forgotten attachments**: warning when a message mentions one and has none.
- **Large files** as links, with your own S3 storage.
- **Auto-reply**, applied on the server for Google and Microsoft.
- **Email links** (`mailto:`) of the browser open in Rustlook: Preferences > General > *Default mail
  application*, or the system's settings.

| Formatting and spelling | Send later and follow-up |
|---|---|
| <img src="docs/screenshots/compose-en.png" alt="A message with bold text, a list and a misspelled word underlined" width="390"> | <img src="docs/screenshots/send-later-en.png" alt="Shortcuts, calendar and time to schedule a message, and the reminder if nobody replies" width="390"> |

### Organising the inbox

- **Folders**: create, rename and delete them, with subfolders, and empty the Trash (right click on
  a folder).
- **Labels** in colours, with keys 1 to 9, stored on the server and compatible with Thunderbird.
- **Virtual folders**: saved searches that are always up to date.
- **Rules** by sender, recipient or subject: move, label, mark as read, star or delete.
- **Several messages at once**: archive, delete, snooze, move, label, star or mark them.
- **Drag** messages to a folder, and files to the message you are writing.
- **Snooze**: messages leave the inbox and come back on the day you choose.
- **Archive** in subfolders by year or month, and automatic archiving of old mail.
- **Unsubscribe** from newsletters with a button in the message.
- **Import** mail from Thunderbird (profiles and mbox), Maildir and Outlook (PST).

| Several messages at once | Snooze |
|---|---|
| <img src="docs/screenshots/selection-en.png" alt="Three messages selected and the bar with what can be done to them" width="390"> | <img src="docs/screenshots/snooze-en.png" alt="Shortcuts and calendar to choose when a message comes back" width="390"> |

| Rules | Unsubscribe |
|---|---|
| <img src="docs/screenshots/rules-en.png" alt="List of rules and the form for a new one" width="390"> | <img src="docs/screenshots/unsubscribe-en.png" alt="A newsletter with the button to unsubscribe" width="390"> |

### Security and privacy

- **Encrypted on the computer**: the database uses SQLCipher, and passwords and tokens are in the
  system's keyring.
- **Signing and encryption** with OpenPGP (PGP/MIME) and S/MIME, creating the keys or importing yours.
- **Warnings** about phishing and forged senders, worked out on the computer without sending anything.
- **Junk mail filter** that learns from what you mark, also on the computer.
- **Your own S3-compatible storage** (optional): encrypted copies of the attachments, and links to
  files instead of attaching them, private and with an expiry date.

| Phishing warning | Keys to sign and encrypt |
|---|---|
| <img src="docs/screenshots/phishing-en.png" alt="Warning in a message whose link opens a different site from the one it shows" width="390"> | <img src="docs/screenshots/encryption-en.png" alt="OpenPGP key and S/MIME certificate of an account in Preferences" width="390"> |

### Calendar, contacts, tasks and news

- **Calendar**: agenda, week and day views next to the month, several calendars, all-day events and
  recurrences.
- **Notices** before each event, with the time you choose for each one.
- **Meeting invitations**: answer them from the message, and invite others to your events.
- **Contacts**: address book with search, several emails and phones, and notes.
- **Contact groups**: type the name of a group as a recipient and the message goes to all its
  members. They stay on this computer; they are not synced.
- **Tasks**: due date, priority, progress and notifications; tasks falling due appear in the
  agenda. They sync over CalDAV (VTODO).
- **News**: RSS, Atom and JSON Feed subscriptions, in folders, with starred items and OPML import
  and export.
- **Two-way sync** of calendar and contacts with CalDAV/CardDAV (Nextcloud, Radicale, Fastmail,
  iCloud…), Google Calendar and Contacts, and Microsoft 365.

| Week view | Meeting invitation |
|---|---|
| <img src="docs/screenshots/week-en.png" alt="Calendar with the events of the week" width="390"> | <img src="docs/screenshots/invitation-en.png" alt="Invitation in a message, with buttons to accept, maybe or decline" width="390"> |

| Contacts | News |
|---|---|
| <img src="docs/screenshots/contacts-en.png" alt="Address book with a contact open" width="390"> | <img src="docs/screenshots/news-en.png" alt="List of news and the summary of one of them" width="390"> |

### The application

- **Your way**: light or dark theme, density, font and size, and three layouts for the mail panes.
- **Keyboard shortcuts** for the usual commands, which you can change.
- **Notifications** of new mail, events, tasks, news and reminders.
- **Every setting** is in Preferences, and also in a text file.
- **Works offline**, and stays open in the background when the window is closed, so that
  notifications arrive (Menu > Quit ends it).
- **Local REST API** for almost everything the application does, documented with OpenAPI 3.2, with
  tokens to use it from other computers: see the [guide](docs/API.md).
- **From the terminal**: import mail, manage the API tokens and see the settings.
- **Languages**: English and Spanish, following the system language.
- **Linux, Windows and macOS**, with packages for the main Linux distributions.

| Appearance | Keyboard shortcuts |
|---|---|
| <img src="docs/screenshots/appearance-en.png" alt="Theme, density and font in Preferences" width="390"> | <img src="docs/screenshots/keyboard-en.png" alt="List of commands with their keys in Preferences" width="390"> |

## Install on Linux

Download the package for your system from
[Releases](https://github.com/valenciaj/Rustlook/releases) and install it (64-bit PC; versions up to
0.3.0 only have the `.deb`):

| System | Command |
|---|---|
| Ubuntu 24.04 or later, Debian 13 | `sudo apt install ./rustlook_<version>-1_amd64.deb` |
| Fedora 43 or later | `sudo dnf install ./rustlook-<version>-1.x86_64.rpm` |
| Arch Linux | `sudo pacman -U rustlook-<version>-1-x86_64.pkg.tar.zst` |
| Any, with Flatpak and [Flathub](https://flathub.org/setup) | `flatpak install Rustlook-<version>-x86_64.flatpak` |
| Any, with Snap | `sudo snap install --dangerous rustlook_<version>_amd64.snap` |
| Any with glibc 2.39 or later, without installing it | `chmod +x Rustlook-<version>-x86_64.AppImage && ./Rustlook-<version>-x86_64.AppImage` |

- **Snap**: if it cannot open the keyring, run
  `sudo snap connect rustlook:password-manager-service`.
- **Flatpak and Snap** are isolated from the system. They keep their own mail and settings, apart
  from those of the other packages, and cannot import Outlook files (PST).
- **AppImage**: it shows HTML mail without WebKit's sandbox, which needs an installed package. The
  mail still has no JavaScript and no remote content. It cannot be the default mail application.

To build the `.deb` yourself:

```
sudo apt install libgtk-4-dev libadwaita-1-dev libwebkitgtk-6.0-dev libssl-dev pkg-config
cargo install cargo-deb
cargo deb -p rustlook        # leaves the package in target/debian/
```

The other formats: `cargo generate-rpm -p crates/rustlook-app`, `makepkg` in `data/arch`,
`flatpak-builder` with `data/flatpak`, `snapcraft` and `scripts/appimage.sh`. The exact steps are in
[linux.yml](.github/workflows/linux.yml).

To publish a version: bump the version in `Cargo.toml`, add the entry to
`data/debian/changelog` and to the metainfo, and create the tag `vX.Y.Z` (with
`git push origin vX.Y.Z` or from GitHub > Releases > *Draft a new release*).
The CI attaches the Linux, Windows and macOS installers to the Release.

## macOS (experimental)

Download the `.dmg` from [Releases](https://github.com/valenciaj/Rustlook/releases), open it and drag
Rustlook to Applications. It is built for Intel; on Apple silicon it needs Rosetta.

The app is not signed with an Apple developer account, so macOS blocks it the first time: try to
open it, go to System Settings > Privacy & Security and click *Open Anyway*.

HTML mail is shown with the system's own web view (WKWebView). Passwords and the database key are
stored in the Keychain. To build it yourself, follow the steps in
[macos.yml](.github/workflows/macos.yml).

## Windows (experimental)

Download the installer, `rustlook_<version>_x64-setup.exe`, from
[Releases](https://github.com/valenciaj/Rustlook/releases). It installs for your user only, without
administrator rights. It is not signed, so Windows may show a warning. Uninstalling keeps your mail,
in `%LOCALAPPDATA%\valenciaj\rustlook`, and your settings, in `%APPDATA%\valenciaj\rustlook`.

To build it, use an [MSYS2](https://www.msys2.org) UCRT64 terminal:

```sh
pacman -S --needed git mingw-w64-ucrt-x86_64-{rust,gcc,pkgconf,openssl,gtk4,libadwaita,adwaita-icon-theme,librsvg,gnupg,libpst,nsis}
export OPENSSL_DIR="$(cygpath -m "$MINGW_PREFIX")" OPENSSL_STATIC=0
cargo build --release -p rustlook
scripts/windows-bundle.sh   # target/windows/rustlook/bin/rustlook.exe
scripts/windows-installer.sh   # target/windows/rustlook_<version>_x64-setup.exe
```

HTML mail is shown with [WebView2](https://developer.microsoft.com/microsoft-edge/webview2/), which
comes with Windows 11 and almost every Windows 10. Without it, messages are shown as text. Passwords
and the database key are stored encrypted for your Windows user (DPAPI).

## Quick start

```
rustlook                     # opens the application
rustlook token new <name>    # creates a token for the API (network mode)
rustlook token list
rustlook token delete <id>
rustlook config              # shows the configuration
```

The language is the system one. To try another: `LANGUAGE=en rustlook`.

Configuration in `~/.config/rustlook/config.toml` (also from Menu > Preferences):

```toml
[api]
enabled = true
network = false      # true: listens on `bind` and requires a token
bind = "0.0.0.0"
port = 8765

[mail]
sync_minutes = 5     # 0: manual only
idle = true          # instant new mail
page_size = 200
[view]
layout = "vertical" # classic (list on top, message below), wide or vertical (3 columns)
[reading]
mark_read_on_open = true
prefer_html = true
remote_images = false
phishing_warnings = true
[compose]
autosave_seconds = 30
suggestions = 6
user_agent = true    # `User-Agent: Rustlook/<version>` header in sent mail
format = "auto"      # auto (HTML only if there is any formatting), html or plain
attachment_reminder = true  # warn if a message mentions an attachment and has none
attachment_words = "attach, attached, …, adjunt*"  # `*`: any ending; empty: the original ones
[spelling]
enabled = true
languages = []       # e.g. ["en_US", "es_ES"]; empty: the system's language
words = []           # your own dictionary
[notifications]
enabled = true
only_when_inactive = true
[background]
keep_running = true  # closing the window does not quit, so that notifications arrive
[calendar]
sync_minutes = 5
agenda_days = 7
view = "agenda"      # agenda, week or day: the last one used
week_start = "monday" # monday, saturday or sunday
day_start_hour = 8   # first hour in view in the day and week views
reminders = true             # notify before the events
default_reminder = true      # also those without their own notice
reminder_minutes = 15
all_day_reminder_hour = 9    # on the day itself
[autoreply]
repeat_days = 4
[send_later]
undo_seconds = 0     # seconds to undo a send (0: sent immediately)
morning_hour = 8     # "tomorrow morning" and "Monday"
afternoon_hour = 16  # "this afternoon"
max_attempts = 5
notify = true
[follow_up]
default_days = 3
flag_when_due = true # star in Sent when due without a reply
notify = true
keep_done_days = 30
[snooze]
mark_unread = true   # when they come back
notify = true
[keyboard.shortcuts]   # only the ones you change; "" leaves a command without a key
mail-reply = "r"
```

Everything can be changed from Preferences > General and takes effect right away, except
the API (on restart).

## Guide

### Calendars and contacts

In Preferences > Calendars and contacts:

- **Any CalDAV/CardDAV server**: address, username and password (for iCloud, an app
  password).
- **Google or Microsoft 365**: "Link" button next to the mail account. It uses the same
  sign-in, without asking for anything else.

They sync when Rustlook opens, every five minutes and with the button in the view. If
something changes here and on the server at the same time, the server's version stays.

### Junk mail

The filter learns from what you mark: "Spam" (button or J key) takes the message to Junk
and "Not spam" (Shift+J) returns it to the inbox. Moving messages to or from that folder
by hand also teaches it. Once it has seen enough of each kind (10 by default), it sets
aside only the new mail that looks like spam. It never sets aside mail from your contacts
and it respects what you already marked. The settings are in Preferences > General > Junk.

### Tasks

In the Tasks tab (Ctrl+4) type at the top and press Enter to add one; the + button opens
the details (due date, priority, status, notes). The checkbox marks it as done. From the
calendar, the ✓ button creates a task for the chosen day.

Tasks live in a calendar, as in CalDAV: those in a Nextcloud, Radicale, Fastmail or iCloud
calendar sync both ways. Google and Microsoft do not store tasks in the calendar, so those
stay on this computer. The settings (order, show completed, notifications, delete old
completed ones…) are in Preferences > Tasks.

### Several messages at once

- **Select**: Ctrl+click adds messages one by one, Shift+click a range and Ctrl+A the whole
  list. The ✓ button above the list (or X) shows checkboxes, to select without the keyboard.
- **Act**: a bar appears below the list to archive, delete, mark as junk, move, label, mark
  as read or star. The usual keys also work on the whole selection.
- **Drag** any of them to a folder of the sidebar to move them all.
- **Leave**: Esc.

Selecting a conversation selects all its messages in the list. Messages from several accounts
can be selected together, but only moved to a folder if they are from the same one. Deleting
from the Trash is permanent, so it asks first. In the API: `POST /v1/messages/batch`.

### Archive

"Archive message" takes the message to its account's archive folder; by default, to a
subfolder per year (`Archive/2025`), or per year and month, like Thunderbird. Missing
subfolders are created automatically. On each sync, automatic archiving moves whatever is
more than N days old (180 by default) from the inbox and, if you want, from Sent and your
own folders; it leaves unread and starred messages. It is off by default. Everything is in
Preferences > General > Archive, with a button to archive now.

### News (RSS and Atom)

In the News tab (Ctrl+5), as in Thunderbird:

- **Subscribe** with the + button: the feed address (RSS, Atom or JSON Feed) or that of a
  website that announces it. Each feed can go in a folder.
- **Read** the summary carried by the feed (without JavaScript) or the web page (W key).
  S stars, U marks as unread, Delete removes and Enter opens in the browser.
- **Import and export** the feed list as OPML (sidebar menu).
- Feeds are checked at startup and every 100 minutes; each one can have its own interval
  or be paused (properties button). The settings are in Preferences > News.

### Keyboard shortcuts

Preferences > Keyboard lists every command with its key. Press one to change it; it works
right away. If another command already uses that key, Rustlook asks before replacing it.
Each change can be undone with its arrow, or all of them with "Restore all".

| Where | Default keys |
| --- | --- |
| Whole window | Ctrl+1 to Ctrl+5 views, Ctrl+N new, F5 sync, Ctrl+F search, Ctrl+, preferences, Ctrl+Q quit |
| Mail | Ctrl+R reply, Ctrl+Shift+R reply to all, Ctrl+L forward, Ctrl+P print, A archive, B snooze, Delete, M read/unread, S star, J spam, Shift+J not spam, 1 to 9 labels, 0 no labels, X select |
| News | S star, U unread, W web page, Enter browser, Delete |
| Composing | Ctrl+Enter send, Ctrl+Shift+A attach, Ctrl+B bold, Ctrl+I italic, Ctrl+U underline, Ctrl+K link |

Keys without Ctrl or Alt only work with the focus on the message or news list.

### Signing and encrypting (OpenPGP and S/MIME)

In Preferences > Encryption:

- **Create** an OpenPGP key or a self-signed S/MIME certificate for each account, or
  **import** the ones you already have (`.asc`, `.pem`, `.p12`/`.pfx`). The secret part is
  stored in the GNOME keyring.
- **Contacts' keys**: import their public key to be able to encrypt to them. S/MIME
  certificates are saved automatically when a signed message arrives.
- **Per account**: system (OpenPGP or S/MIME), which key to use and whether to always sign
  or encrypt.

When composing, the pencil and padlock buttons sign and encrypt. Encrypting needs the key
of every recipient. When reading, a strip says whether the message was encrypted and
whether the signature is valid. It interoperates with GnuPG/Thunderbird and with OpenSSL.

### Conversations

The list shows one row per thread, with the number of messages; clicking it opens the
first unread one. The arrow on the left expands the thread as a reply tree (nested view).
In the reader, a strip with the whole conversation, including your replies in Sent, lets
you jump from one message to another.

In Preferences > General > Conversations: whether to group, nested view, threads expanded
on open, group by subject too ("Re: Report" with "Report"), include other folders and the
order. In the API: `GET /v1/folders/{id}/threads` and `GET /v1/messages/{id}/thread`.

### Labels and virtual folders

- **Labels**: the bookmark button on an open message, or keys 1 to 9 (0 removes them all).
  They are stored on the server as IMAP keywords, so they are visible in Thunderbird and
  on other computers; the five built-in ones are the same as Thunderbird's.
- **Virtual folders**: saved searches that appear in the sidebar. Create them from the
  list's magnifying glass ("Save as virtual folder" button) or in Preferences > Labels.
  They combine text, account, label, unread, starred, attachments and date.
- In any search, `from:`, `to:`, `subject:` and `body:` restrict a term to that field
  (e.g. `from:acme subject:invoice`). The Spanish `de:`, `para:`, `asunto:` and `cuerpo:`
  work too.

### Importing from Thunderbird and Outlook

Menu > Import mail… (or Preferences > Import). Rustlook finds Thunderbird profiles by
itself (Snap and Flatpak too); it also accepts mbox files, folders with mbox or Maildir,
and Outlook PST/OST files. You choose the account and the messages are uploaded to it
under the "Imported" folder, with the same folder tree, their date, read/starred/answered
and Thunderbird's labels. Whatever is already in the account is not duplicated, so it can
be repeated. PST needs `readpst` (`sudo apt install pst-utils`). From the terminal:

```sh
rustlook import thunderbird ~/.thunderbird/abcd.default-release ana@example.com
rustlook import pst ~/Documents/Outlook.pst ana@example.com
```

### Send later and follow-up

- In the composer, the **clock button**: shortcuts ("In one hour", "This afternoon",
  "Tomorrow morning", "Monday morning") or a date and time by hand. "Send" becomes
  "Schedule".
- **Remind me if nobody replies**: if no reply arrives in N days, it notifies you and stars
  the message in Sent. It goes away by itself when the reply arrives.
- **Undo send**: with Preferences > Sending > "Undo send" above 0 s, the message waits that
  many seconds and the notice has an "Undo" button.
- Menu > **Scheduled and follow-up**: send now, edit or cancel what is scheduled, and
  snooze or dismiss reminders.
- Scheduled messages go out **while Rustlook is open**; if it was closed at that time, they
  go out when it opens. On failure, it retries after 1, 2, 4… minutes and then notifies you.

### Snoozing messages

The clock button on an open message, or the B key, hides it until the day and time you choose;
it also works with several selected. Then it returns to the top of its folder, unread and with
a notification (both can be turned off in Preferences > General > Snoozed messages).

Meanwhile it is in "Snoozed", in the sidebar, where you can change the date or bring it back,
and searches and labels still find it. Snoozing only happens in this Rustlook: on the server the
message does not move, so other programs still show it. Messages come back while Rustlook is
open; if it was closed, when it opens. In the API: `PUT /v1/messages/{id}/snooze`.

### Opening attachments

Double-click an attachment (or press Enter on it) to open it with the default program of your
system. The button next to it saves it.

- **Dangerous files**: Rustlook asks first if the file can run code: programs, scripts, installers,
  shortcuts, disk images and Office files with macros. It looks at the content too, not only at
  the name.
- **You open a read-only copy**, in `~/.cache/rustlook` on Linux, which is deleted when you quit
  Rustlook. To edit a file and keep the changes, save it first.

### Drag and drop

- **Messages to a folder**: drag one from the list to a folder of the sidebar, which is highlighted
  if they can be moved there (only within the same account). A conversation takes all its messages
  in the list, and a selected message, the whole selection.
- **Files to a message**: drop them anywhere on the message you are writing to attach them. Folders
  cannot be attached: compress them first.

### S3 storage for attachments and links

In Preferences > Storage you can connect a bucket of Amazon S3, MinIO, Cloudflare R2, Backblaze
B2 or any other compatible service. Create it as **private**; Rustlook needs a key that can
read, write and delete in it. "Check" tests the settings before saving them. The secret key is
stored in the keyring.

- **Links to files**: when composing, the link button uploads a file (up to 5 GB) and writes its
  address in the message. When attaching something large (10 MB by default), Rustlook offers to
  send it as a link.
- **Private links** are signed: the bucket stays closed and the link expires, after 7 days at
  most (a limit of S3). The days count from sending, also for drafts and scheduled messages.
  Whoever has the link can download the file until then.
- **Public links** do not expire, but you have to allow anyone to read the `shared` folder of
  the bucket, or serve it from a domain of your own.
- **Attachments of your mail** (off by default): they are uploaded in the background. If you turn
  off "Keep a copy on this computer" they take no space, and are downloaded when you save them;
  if the bucket no longer has them, they are taken from the mail server.
- **Back to this computer**: "Bring back" downloads the attachments that are only in the bucket
  and turns the local copy on again.
- **Changing to another bucket**: type its details in Server and press "Copy and change".
  Attachments and shared files are copied, and the settings only change once everything is there.
  If it is interrupted, press it again to go on. The old bucket is left as it was: keep it until
  the links you have already sent expire, since they still point to it.
- **Shared files**: the list at the end of the page lets you copy a new link or delete the file,
  which cancels its links.

**What is encrypted.** The attachments of your mail are encrypted on this computer before uploading
them (AES-256-GCM), with a key kept in Rustlook's encrypted database. Whoever runs the storage only
sees how many there are and their size. Those uploaded by earlier versions are replaced by encrypted
copies in the next upload; a bucket that keeps old versions of its objects still has the previous
ones. Without the database they cannot be opened, but the originals are still on the mail server if they were there. It
can be turned off with "Encrypt before uploading".

**Files sent as links are not encrypted**: whoever runs the storage, or has the link, can read them,
even if the message is encrypted with OpenPGP or S/MIME. The composer says so, and if the message
will be encrypted it suggests attaching the file instead. In the API: `/v1/storage` (also `/restore`
and `/move`) and `/v1/shared-files`.

### Google and Microsoft accounts

Gmail and Outlook/Microsoft 365 use OAuth 2.0 (sign-in in the browser, without storing the
password). It needs the client ID of an application registered with each provider, in
Preferences > Cloud accounts or in the file:

```toml
[oauth.google]       # Google Cloud: "Desktop app", Gmail API enabled
client_id = "…apps.googleusercontent.com"   # Gmail, Calendar and CardDAV APIs
client_secret = "…"  # Google asks for it in desktop apps too
[oauth.microsoft]    # Microsoft Entra: public client, redirect http://localhost
client_id = "…"      # permissions IMAP.AccessAsUser.All, SMTP.Send, offline_access and
                     # MailboxSettings.ReadWrite, Calendars.ReadWrite and
                     # Contacts.ReadWrite (Graph)
```

Accounts authorised before Rustlook requested calendar and contacts must be authorised
again (Accounts > edit > Reauthorise).

Default ones can be built in at compile time with `RUSTLOOK_GOOGLE_CLIENT_ID`,
`RUSTLOOK_GOOGLE_CLIENT_SECRET` and `RUSTLOOK_MICROSOFT_CLIENT_ID`.

There is a [guide to the API](docs/API.md) with examples. Its reference is [`crates/rustlook-api/openapi/rustlook.yaml`](crates/rustlook-api/openapi/rustlook.yaml) (OpenAPI 3.2), also served at `/openapi.yaml`.

License: [GPL-3.0-or-later](LICENSE). Commercial license available: see [LICENSING.md](LICENSING.md).
