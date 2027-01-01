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

More: [all the screenshots](docs/SCREENSHOTS.md), by topic.

## Contents

- [What it does](#what-it-does): [Reading and finding mail](#reading-and-finding-mail) · [Writing and sending](#writing-and-sending) · [Organising the inbox](#organising-the-inbox) · [Security and privacy](#security-and-privacy) · [Calendar, contacts, tasks, notes and news](#calendar-contacts-tasks-notes-and-news) · [The application](#the-application)
- [Install on Linux](#install-on-linux)
- [macOS (experimental)](#macos-experimental)
- [Windows (experimental)](#windows-experimental)
- [Quick start](#quick-start)
- [Guide](#guide): [Calendars and contacts](#calendars-and-contacts) · [Junk mail](#junk-mail) · [Tasks](#tasks) · [Notes](#notes) · [Several messages at once](#several-messages-at-once) · [Archive](#archive) · [News (RSS and Atom)](#news-rss-and-atom) · [Keyboard shortcuts](#keyboard-shortcuts) · [Signing and encrypting (OpenPGP and S/MIME)](#signing-and-encrypting-openpgp-and-smime) · [Conversations](#conversations) · [Labels and virtual folders](#labels-and-virtual-folders) · [Importing from Thunderbird and Outlook](#importing-from-thunderbird-and-outlook) · [Exporting and saving messages](#exporting-and-saving-messages) · [Send later and follow-up](#send-later-and-follow-up) · [Read receipts](#read-receipts) · [Snoozing messages](#snoozing-messages) · [Notifications](#notifications) · [Writing with formatting](#writing-with-formatting) · [Translating messages](#translating-messages) · [Opening attachments](#opening-attachments) · [Drag and drop](#drag-and-drop) · [Sync between your devices](#sync-between-your-devices) · [S3 storage for attachments and links](#s3-storage-for-attachments-and-links) · [Backups](#backups) · [JMAP accounts](#jmap-accounts) · [Google and Microsoft accounts](#google-and-microsoft-accounts)

## What it does

### Reading and finding mail

- **Accounts**: several IMAP/SMTP, JMAP, Gmail and Outlook/Microsoft 365 accounts (OAuth, without
  storing the password), with a unified inbox.
- **Sync**: only what has changed, every few minutes, with a button and with instant new mail (IDLE
  or JMAP).
- **Conversations**: list grouped by threads, with a nested view of the replies, yours included.
- **Search**: local, in the full text of all your mail. `from:`, `to:`, `subject:` and
  `body:` narrow it down, and so do the filters: dates, attachments, size, label, account…
- **Pictures of people** in the list and in the message: those of your contacts and the ones that come
  in the message (`Face`, `X-Face` or an attached vCard). They are never looked up on the internet.
- **HTML mail** without JavaScript or remote content; loading remote images is up to you.
- **Translation** (optional) of the messages in other languages, with your OpenAI key.
- **Attachments** open with a double click in your default program, with a warning for dangerous
  files, or are saved.
- **Print** messages or save them as PDF, `.eml`, web page or text.

| Conversations | Search |
|---|---|
| <img src="docs/screenshots/conversation-en.png" alt="A conversation of four messages, expanded in the list and in the reader" width="390"> | <img src="docs/screenshots/search-en.png" alt="Search results and the message found" width="390"> |

### Writing and sending

- **Reply** (to the Reply-To address if there is one), reply to all and forward with attachments,
  keeping the formatting of the original.
- **Formatting**: titles, sizes, colours, lists, quotes, tables, links and embedded images; or plain
  text.
- **Spelling checker** while you write, with several languages at once and your own dictionary.
- **Recipients** completed from your contacts, with Cc and Bcc.
- **Drafts** saved automatically, several **signatures** per account, **reusable blocks** and
  **templates**.
- **Aliases**: several sender addresses per account; replies go out from the one that was written to.
- **Send later**, at the time you choose, and **undo send** for a few seconds.
- **Follow-up**: "remind me if nobody replies" in the days you choose.
- **Read receipts**: ask for them, and decide each time whether to send yours.
- **Forgotten attachments**: warning when a message mentions one and has none.
- **Large files** as links, with your own S3 storage.
- **Auto-reply**, applied on the server for Google and Microsoft.
- **Email links** (`mailto:`) of the browser open in Rustlook: Preferences > General > *Default mail
  application*, or the system's settings.

| Formatting and spelling | Send later and follow-up |
|---|---|
| <img src="docs/screenshots/compose-en.png" alt="A message with bold text, a list and a misspelled word underlined" width="390"> | <img src="docs/screenshots/send-later-en.png" alt="Shortcuts, calendar and time to schedule a message, and the reminder if nobody replies" width="390"> |

### Organising the inbox

- **Folders**: create, rename and delete them, with subfolders, and empty the Trash and Junk (right
  click on a folder).
- **Labels** in colours, with keys 1 to 9, stored on the server and compatible with Thunderbird.
- **Virtual folders**: saved searches that are always up to date.
- **Rules** by sender, recipient or subject: move, label, mark as read, star or delete.
- **Several messages at once**: archive, delete, snooze, move, label, star or mark them.
- **Drag** messages to a folder, and files to the message you are writing.
- **Snooze**: messages leave the inbox and come back on the day you choose.
- **Archive** in subfolders by year or month, and automatic archiving of old mail.
- **Unsubscribe** from newsletters with a button in the message.
- **Import** mail from Thunderbird (profiles and mbox), Maildir and Outlook (PST), and **export**
  messages, folders or whole accounts to mbox or `.eml`.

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
- **The address of each link**, in the corner of the message when you point at it, like in a browser:
  yellow if it is not the sender's site, and red if it is a known dangerous one. The list, from
  [Phishing.Database](https://github.com/Phishing-Database/Phishing.Database) (MIT), is downloaded
  once a day and looked up on the computer.
- **Junk mail filter** that learns from what you mark, also on the computer.
- **Backups** of everything in one encrypted file, by hand or automatic, to restore here or on
  another computer.
- **Your own S3-compatible storage** (optional): encrypted copies of the attachments, and links to
  files instead of attaching them, private and with an expiry date.

| Phishing warning | Keys to sign and encrypt |
|---|---|
| <img src="docs/screenshots/phishing-en.png" alt="Warning in a message whose link opens a different site from the one it shows" width="390"> | <img src="docs/screenshots/encryption-en.png" alt="OpenPGP key and S/MIME certificate of an account in Preferences" width="390"> |

| Backups | Sync between your devices |
|---|---|
| <img src="docs/screenshots/backups-en.png" alt="Making, restoring and scheduling backups in Preferences" width="390"> | <img src="docs/screenshots/devices-en.png" alt="Where to leave the data and the code to join another device, in Preferences" width="390"> |

### Calendar, contacts, tasks, notes and news

- **Calendar**: agenda, week and day views next to the month, several calendars, all-day events and
  recurrences.
- **Notices** before each event, with the time you choose for each one.
- **Meeting invitations**: answer them from the message, and invite others to your events.
- **Contacts**: address book with search, categories, custom fields and notes. It finds duplicates
  and merges them, showing the result first.
- **Contact groups**: type the name of a group as a recipient and the message goes to all its
  members. They stay on this computer; they are not synced.
- **Tasks**: in your own groups, with subtasks, dependencies, labels, progress, due date, priority and
  notifications; tasks falling due appear in the agenda. They sync over CalDAV (VTODO).
- **Notes**: a board of coloured sticky notes, in groups, with search.
- **News**: RSS, Atom and JSON Feed subscriptions, in folders, with starred items and OPML import
  and export.
- **Two-way sync** of calendar and contacts with CalDAV/CardDAV (Nextcloud, Radicale, Fastmail,
  iCloud…), Google Calendar and Contacts, and Microsoft 365. Changes made on both sides are combined,
  and you can review them. What other programs add to an event, such as guests, is kept.
- **Import and export** contacts (`.vcf`) and calendars (`.ics`).

| Week view | Meeting invitation |
|---|---|
| <img src="docs/screenshots/week-en.png" alt="Calendar with the events of the week" width="390"> | <img src="docs/screenshots/invitation-en.png" alt="Invitation in a message, with buttons to accept, maybe or decline" width="390"> |

| Contacts | News |
|---|---|
| <img src="docs/screenshots/contacts-en.png" alt="Address book with a contact open" width="390"> | <img src="docs/screenshots/news-en.png" alt="List of news and the summary of one of them" width="390"> |

| Task groups, subtasks and progress | Notes |
|---|---|
| <img src="docs/screenshots/tasks-en.png" alt="Tasks of several groups, with labels, subtasks and progress bars" width="390"> | <img src="docs/screenshots/notes-en.png" alt="Board of coloured notes in groups" width="390"> |

### The application

- **Your way**: light or dark theme, density, font and size, and three layouts for the mail panes, with dividers
  you can drag.
- **Command palette** (Ctrl+Shift+P): type a few letters to run any command or go to a folder.
- **Keyboard shortcuts** of one key or two in a row, which you can change.
- **Notifications your way**: by type and, for mail, by account, folder, sender and priority.
- **Every setting** is in Preferences (at the bottom of the left column), by topic and with a search,
  and also in a text file.
- **Works offline**, and stays open in the background when the window is closed, so that
  notifications arrive (Menu > Quit ends it).
- **Same settings on all your devices**: also signatures, templates, rules, labels, notes and whatever
  else is only on the computer, encrypted, through your own mail, a folder or your S3 storage.
- **Local REST API** for almost everything the application does, documented with OpenAPI 3.2, with
  tokens to use it from other computers: see the [guide](docs/API.md).
- **Webhooks** (none by default): signed JSON to the addresses you choose when mail arrives, a task is
  completed, an account stops syncing… See the [guide](docs/API.md#webhooks).
- **From the terminal**: import and export mail, manage the API tokens and see the settings.
- **Languages**: English and Spanish, following the system language. You can
  [add yours](CONTRIBUTING.md#translating).
- **Linux, Windows and macOS**, with packages for the main Linux distributions.

| Appearance | Keyboard shortcuts |
|---|---|
| <img src="docs/screenshots/appearance-en.png" alt="Theme, density and font in Preferences" width="390"> | <img src="docs/screenshots/keyboard-en.png" alt="List of commands with their keys in Preferences" width="390"> |

| Command palette | Notifications your way |
|---|---|
| <img src="docs/screenshots/palette-en.png" alt="Commands that match the letters typed, with their keys" width="390"> | <img src="docs/screenshots/notifications-en.png" alt="What to notify about, in Preferences" width="390"> |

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
They are only built then: pull requests just run the tests on Linux, and `main` runs them on Windows
and macOS too. To try the packages before a release, start
their workflows by hand from the Actions tab (*Run workflow*).

### On KDE Plasma

Rustlook has an icon in the system tray. Closing the window hides it there: click the icon to bring it
back, or right-click it to write a message or quit. Pointing at it says how many unread messages
there are. Passwords are kept in KWallet, or in GNOME Keyring if it is installed.

## macOS (experimental)

Download the `.dmg` from [Releases](https://github.com/valenciaj/Rustlook/releases), open it and drag
Rustlook to Applications. It is built for Intel; on Apple silicon it needs Rosetta.

The app is not signed with an Apple developer account, so macOS blocks it the first time: try to
open it, go to System Settings > Privacy & Security and click *Open Anyway*.

Every command is in the menu bar at the top of the screen, with its key. Cmd takes the place of Ctrl.
Closing the window hides it, and the icon in the Dock brings it back; that icon also shows how many
unread messages the inboxes have.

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

Rustlook has an icon next to the clock. Closing the window hides it there: click the icon to bring it
back, or right-click it to write a message or quit. Pointing at it says how many unread messages
there are, and the notifications are those of Windows.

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
folders_width = 0    # pixels; these three change by dragging the dividers. 0: automatic
list_width = 0       # pixels, with 3 columns
list_height = 0      # percent, with the message below
[reading]
mark_read_on_open = true
prefer_html = true
remote_images = false
phishing_warnings = true
dangerous_sites = true
after_removing = "next"  # after deleting, archiving, moving or snoozing: next, previous or nothing
[compose]
autosave_seconds = 30
suggestions = 6
user_agent = true    # `User-Agent: Rustlook/<version>` header in sent mail
format = "auto"      # auto (HTML only if there is any formatting), html or plain
keep_original_format = true  # replies and forwards keep the original's formatting
attachment_reminder = true  # warn if a message mentions an attachment and has none
attachment_words = "attach, attached, …, adjunt*"  # `*`: any ending; empty: the original ones
[spelling]
enabled = true
languages = []       # e.g. ["en_US", "es_ES"]; empty: the system's language
words = []           # your own dictionary
[notifications]
enabled = true       # new mail; the other kinds have theirs in their own section
only_when_inactive = true  # mail and news, except the urgent ones
[background]
keep_running = true  # closing the window does not quit, so that notifications arrive
unread_badge = true  # unread messages on the icon (macOS and Windows)
[calendar]
sync_minutes = 5
instant = true       # upload changes at once and ask the servers every minute
agenda_days = 7
view = "agenda"      # agenda, week or day: the last one used
week_start = "monday" # monday, saturday or sunday
day_start_hour = 8   # first hour in view in the day and week views
reminders = true             # notify before the events
default_reminder = true      # also those without their own notice
reminder_minutes = 15
all_day_reminder_hour = 9    # on the day itself
conflicts = "newest" # same change here and on the server: newest, local or server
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
[receipts]
request = false      # ask for a read receipt in new messages
answer = "ask"       # when someone asks for one: ask (you decide each time) or never
[backup]
auto = false
folder = ""          # where they are left; empty: none are made
every_days = 1
keep = 7             # the oldest ones are deleted
[keyboard.shortcuts]   # only the ones you change; "" leaves a command without a key
mail-reply = "r"
view-calendar = "g c"    # two keys in a row
```

Everything can be changed from Preferences and takes effect right away, except
the API (on restart).

## Guide

### Calendars and contacts

In Preferences > Calendars and contacts:

- **Any CalDAV/CardDAV server**: address, username and password (for iCloud, an app
  password).
- **Google or Microsoft 365**: "Link" button next to the mail account. It uses the same
  sign-in, without asking for anything else.

They sync when Rustlook opens, every five minutes and with the button in the view.

If an event, a task or a contact is changed both here and on the server, the changes are
combined field by field: moving a meeting here and changing its room on the phone keeps
both. If both sides changed the same field, the most recent change is used (or always this
computer's or the server's, in Preferences > Calendars and contacts) and a notice
lets you review the two versions and choose. Something changed on one side and deleted on
the other is kept.

#### Contacts and calendar files

The ⋮ button of Contacts and of Calendar imports and exports files that other programs
understand: `.vcf` (vCard) and `.ics` (iCalendar, with the tasks).

- What was already there is not repeated, so the same file can be imported twice.
- In a calendar or address book that syncs, what is imported is uploaded to the server.
- Of the contacts, the name, emails, phones, organisation and notes are kept; not the photo,
  the postal address or the birthday.
- If a single day of a recurring event was moved or cancelled, that day is left as the rest of
  the series. Rustlook says how many there are when it finishes.

### Junk mail

The filter learns from what you mark: "Spam" (button or J key) takes the message to Junk
and "Not spam" (Shift+J) returns it to the inbox. Moving messages to or from that folder
by hand also teaches it. Once it has seen enough of each kind (10 by default), it sets
aside only the new mail that looks like spam. It never sets aside mail from your contacts
and it respects what you already marked. The settings are in Preferences > Junk.

### Tasks

In the Tasks tab (Ctrl+4) type at the top and press Enter to add one; the + button opens
the details (due date, priority, status, notes). The checkbox marks it as done. From the
calendar, the ✓ button creates a task for the chosen day.

- **Groups**: *New group*, on the left, creates one (Invoicing, Shopping…) on this computer or in
  a CalDAV account, ready to type its tasks one after another. Choose it to see only its tasks;
  *All tasks* shows them by group, each with a + button to add to it. The ⋮ button, or a right
  click on the group, renames or deletes it. In CalDAV and in the API they are task lists.
- **Move** a task to another group: open it and change *Group*. Its subtasks go with it.
- **Subtasks**: the + button of a task adds one inside it, or choose *Part of* in the details.
  Completing the main task completes its subtasks; deleting it deletes them.
- **Dependencies**: *Waits for*, in the details, chooses the tasks of the group to finish
  before. Until then, the task cannot be marked as done.
- **Labels**: the same ones as in mail, with their colours, or new ones. Choose one on the left
  to see its tasks from all the groups.
- **Progress**: a task with subtasks shows the average of theirs, and each group, as a project,
  that of its main tasks. For the rest, set the percentage in the details.

With CalDAV, subtasks, labels and progress are also seen in other programs that support them,
such as Nextcloud Tasks. Dependencies follow a newer standard (RFC 9253) that few support.

A group that is also a calendar, such as *Personal*, cannot be deleted from here.

Tasks live in a calendar, as in CalDAV: those in a Nextcloud, Radicale, Fastmail or iCloud
calendar sync both ways. Google and Microsoft do not store tasks in the calendar, so those
stay on this computer. The settings (order, show completed, notifications, delete old
completed ones…) are in Preferences > Tasks.

### Notes

In the Notes tab (Ctrl+6), a board of sticky notes:

- **Write** with the + button (Ctrl+N). There is no need to save: it is done while typing.
- **Group** them: create groups with the folder button and drag each note to its own.
  Deleting a group keeps its notes.
- **Colour and pin**: seven colours, and the pinned ones go first.
- **Search** with Ctrl+F, in titles and texts.

Notes stay on this computer, in the encrypted database. The order and the colour of new ones
are in Preferences > Notes. In the API: `/v1/notes` and `/v1/note-groups`.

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
Preferences > Archive, with a button to archive now.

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

**Command palette** (Ctrl+Shift+P, or the main menu): type a few letters and press Enter to run
any command, go to a folder, label or virtual folder, or move and label the open message. The
first letters of each word are enough, accents do not matter, and each command shows its key.

Preferences > Keyboard lists every command with its key. Press one to change it; it works right
away. A shortcut can be one key or two in a row (G and then I). If another command already uses
that key, Rustlook asks before replacing it. Each change can be undone with its arrow, or all
of them with "Restore all".

| Where | Default keys |
| --- | --- |
| Whole window | Ctrl+1 to Ctrl+6 views, Ctrl+N new, F5 sync, Ctrl+F search, Ctrl+Shift+P command palette, Ctrl+, preferences, Ctrl+F1 shortcuts, Ctrl+Q quit |
| Folders | G and then I inbox, T sent, D drafts, A archive, J junk, B trash |
| Mail | N next, P previous, V move, L labels, Ctrl+R reply, Ctrl+Shift+R reply to all, Ctrl+L forward, Ctrl+P print, Ctrl+Shift+S save as, A archive, B snooze, Delete, M read/unread, S star, J spam, Shift+J not spam, 1 to 9 labels, 0 no labels, X select |
| News | S star, U unread, W web page, Enter browser, Delete |
| Composing | Ctrl+Enter send, Ctrl+Shift+A attach, Ctrl+B bold, Ctrl+I italic, Ctrl+U underline, Ctrl+K link |

Keys without Ctrl or Alt do nothing while you type. Those for mail and news do not work either
with the focus on the folders or feeds. After G, a card shows the keys that can follow.

On macOS, Cmd takes the place of Ctrl, and three keys change: Shift+Cmd+N syncs, Cmd+/ opens the
shortcuts and the delete key also deletes messages. In the settings, Cmd is written `<Control>` and
Ctrl `<Super>`, so that the same shortcuts work on all your computers.

### Signing and encrypting (OpenPGP and S/MIME)

In Preferences > Encryption:

- **Create** an OpenPGP key or a self-signed S/MIME certificate for each account, or
  **import** the ones you already have (`.asc`, `.pem`, `.p12`/`.pfx`). The secret part is
  stored in the system keyring.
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

In Preferences > Receiving and reading > Conversations: whether to group, nested view, nested messages
collapsed or expanded, group by subject too ("Re: Report" with "Report"), include other folders and the
order. In the API: `GET /v1/folders/{id}/threads` and `GET /v1/messages/{id}/thread`.

### Labels and virtual folders

- **Labels**: the bookmark button on an open message, or keys 1 to 9 (0 removes them all).
  They are stored on the server as IMAP keywords, so they are visible in Thunderbird and
  on other computers; the five built-in ones are the same as Thunderbird's.
- **Virtual folders**: saved searches that appear in the sidebar. Create them from the
  list's magnifying glass ("Save as virtual folder" button) or in Preferences > Labels.
  They can use the same filters as the search.
- **Search filters**: the "Filters" button next to the search text. Sender, recipient,
  account, label, dates, attachments, size, unread and starred, alone or combined with the
  text. A line under the search says what is being filtered, with a button to remove it. In
  the API: `GET /v1/search`.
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

### Exporting and saving messages

- **One message**: the printer button of the open message also saves it as PDF, `.eml` (the
  original), web page or text. Ctrl+Shift+S saves it as `.eml`.
- **Many**: Menu > Export mail…, right click on a folder > Export…, or select several messages
  and press the save button. Choose the format:
  - **mbox**: one file per folder, with read, starred, answered and labels. Thunderbird and
    Rustlook can import it.
  - **.eml**: one file per message, exactly as it was received.

Everything goes in a new folder or file: nothing is overwritten. What is not on the computer is
downloaded from the server. Encrypted messages stay encrypted; the rest can be read by anyone who
has the files. From the terminal:

```sh
rustlook export mbox ana@example.com ~/Documents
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

### Read receipts

- **Asking for one**: in the composer, the clock button > "Ask for a read receipt". To always ask,
  Preferences > Sending > Read receipts. When it arrives, the message in Sent says who has read it
  and when.
- **When someone asks you**: a strip in the message lets you send it or not. Rustlook never sends
  one by itself, and it tells you if it would go to an address other than the sender's. You can
  also turn the question off.

No receipt does not mean that nobody has read it: many programs do not send them, and anyone can
refuse. In the API: `GET` and `POST /v1/messages/{id}/receipts`.

### Snoozing messages

The clock button on an open message, or the B key, hides it until the day and time you choose;
it also works with several selected. Then it returns to the top of its folder, unread and with
a notification (you can turn off the first in Preferences > Receiving and reading > Snoozed messages and the
second in Preferences > Notifications).

Meanwhile it is in "Snoozed", in the sidebar, where you can change the date or bring it back,
and searches and labels still find it. Snoozing only happens in this Rustlook: on the server the
message does not move, so other programs still show it. Messages come back while Rustlook is
open; if it was closed, when it opens. In the API: `PUT /v1/messages/{id}/snooze`.

### Notifications

Preferences > Notifications has a switch for each type (mail, tasks, news, snoozed messages…), the
notices before events, and the exceptions:

- **Mail**: by account, folder, sender and the priority set by whoever sent it.
- **Events** by calendar, **tasks** by calendar and priority, and **news** by feed.
- Each exception notifies, notifies as urgent (also with the window in front) or keeps quiet. They
  win over the switches: with mail off, you can still be told about what your boss sends. If
  several match, the first one in the list decides.

Mail is notified once, while unread, in the inbox and in your own folders. Sent, Drafts, Trash,
Junk and Archive only notify if an exception names them. In the API: `/v1/notification-rules`.
### Writing with formatting

The bar above the text has everything:

- **Style, size and colour**: titles, four sizes, monospace, text colour and highlight.
- **Quote**: press Enter on an empty line to leave it. **Alignment** and **horizontal line**.
- **Table**: choose its size. Tab goes to the next cell and, in the last one, adds a row. With the
  cursor in a table, the same button adds and removes rows and columns.

At the top of the window:

- **Reusable blocks**: pieces of text with their formatting (rates, directions, bank details…) to
  insert where the cursor is. Select some text to save it as a block.
- **Templates**: whole messages, with their subject and formatting.
- **Signature**: changes the signature of this message. Signatures are created in *Accounts →
  Edit*, as many as you want, and one of them can be the default.

A message with formatting also carries a plain text version, where tables are drawn with characters.

### Translating messages

When you open a message that is not in the language of Rustlook, a strip offers to translate it. It
is off by default, and set up in Preferences > Translation:

- **Detecting the language**: done by [Jev](https://docs.typesafe.ai), the TypeSafe model. It needs
  your TypeSafe API key.
- **Translating**: done by OpenAI, with your API key. The list starts with GPT-6 Luna, GPT-6.1 Terra,
  GPT-6.2 Sol and GPT-6.3 Astra, from the cheapest to the most capable; add any other by typing its
  name in the OpenAI API, or remove those you do not use. The marked one is used by the button, and
  the others are in its menu.
- **Showing it**: instead of the original (a button switches between them), above it or next to it.

What leaves the computer: Jev receives the beginning of each message you open, and OpenAI the whole
text, but only when you press *Translate*. Encrypted messages, drafts and the ones you sent are never
sent. Both services charge you for the use. The keys are stored in the keyring.

The formatting, links and images are always those of the original: the translation can only change the
text. Replies, printing and search still use the original, and a translation is forgotten when
Rustlook is closed. In the API: `/v1/messages/{id}/language` and `/v1/messages/{id}/translation`.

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

### Sync between your devices

In Preferences > Devices, press "Start" on the first computer and copy the code it gives you; on
the others, enter that code in the same place.

- **Where it is left**: in a folder of your mail (nothing to set up), in a folder that Nextcloud,
  Dropbox or Syncthing copies, or in your S3 storage. Choose the same one on every device.
- **What is synced**: settings, signatures, aliases, templates, text blocks, rules, notification
  rules, labels, virtual folders, snoozed messages, notes, contact groups, news subscriptions, what
  the junk filter has learned, and the calendars, tasks and contacts that are not on any server. Each
  group can be turned off.
- **What is not**: passwords, encryption keys, accounts, the API, storage and backup settings,
  scheduled messages, the automatic reply and webhooks (each device would send them).
- **Privacy**: everything is encrypted before leaving the computer. Whoever has the code can read
  it: if you lose a device, stop on all of them and start again.
- **If you change the same thing on two devices**, the newest change wins; of a template's text,
  both versions are kept, and also of a note's.
- **Restoring a backup** turns the sync off on that computer, so that the others do not undo it.

How it works: [docs/DEVICE_SYNC.md](docs/DEVICE_SYNC.md).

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

### Backups

In Preferences > Backups, "Make a backup…" saves in a single file everything Rustlook has: mail,
calendars, contacts, settings, passwords and encryption keys. The file is encrypted with the
password you choose. **Keep that password**: without it nobody can open the backup.

- **Restore** it from the same page or, on a new computer, from the welcome screen. It replaces
  everything there is, and Rustlook restarts. If the database cannot be opened (for example, because
  the keyring was lost), the error screen has the same button.
- **Undo**: what there was before the last restore is kept, and takes up space, until you delete it
  from that page.
- **Automatic**: choose a folder and a password, and how often. They are made while Rustlook is open
  and the oldest ones are deleted. Several computers can share the folder.
- **Nothing is sent twice**: scheduled messages whose time has passed do not go out after restoring;
  they are left in Menu > Scheduled and follow-up for you to decide. If the backup is more than a day
  old, the auto-reply of IMAP accounts is turned off.
- Attachments kept only in an S3 bucket are not in the backup, but the key to open them is.
- A backup from a newer version cannot be restored in an older one.

In the API: `/v1/backups` makes and lists the automatic ones.
### JMAP accounts

JMAP is a newer protocol that receives and sends mail over HTTPS. Some servers have it, such as
Fastmail, Stalwart or Cyrus. When adding the account, choose *Protocol > JMAP* and enter the address
of the server (`https://example.com`) or, if the provider gives one, that of its session.

- **Fastmail** does not accept your password: create an API token in its settings, with access to
  mail and sending, and choose *Sign in with > API token*.
- Only the mail uses JMAP. For calendars and contacts, add a CalDAV/CardDAV account.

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
