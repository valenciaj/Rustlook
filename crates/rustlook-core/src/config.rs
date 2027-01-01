// SPDX-License-Identifier: GPL-3.0-or-later
//! Application configuration.

use rustlook_i18n::tr;
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

/// General configuration (`~/.config/rustlook/config.toml`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub api: ApiConfig,
    /// OAuth applications registered with Google and Microsoft.
    pub oauth: OAuthConfig,
    pub mail: MailConfig,
    pub reading: ReadingConfig,
    pub threads: ThreadsConfig,
    pub compose: ComposeConfig,
    pub notifications: NotificationConfig,
    pub calendar: CalendarConfig,
    pub tasks: TasksConfig,
    pub autoreply: AutoReplyConfig,
    pub labels: LabelsConfig,
    pub spam: SpamConfig,
    pub archive: ArchiveConfig,
    pub import: ImportConfig,
    pub send_later: SendLaterConfig,
    pub follow_up: FollowUpConfig,
    pub appearance: AppearanceConfig,
    pub view: ViewConfig,
    pub feeds: FeedsConfig,
    pub keyboard: KeyboardConfig,
    pub storage: StorageConfig,
    pub background: BackgroundConfig,
    pub snooze: SnoozeConfig,
    pub spelling: SpellingConfig,
    pub device_sync: DeviceSyncConfig,
    pub notes: NotesConfig,
    pub receipts: ReceiptsConfig,
    pub backup: BackupConfig,
    pub translation: TranslationConfig,
}

/// How a translated message is shown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranslationView {
    /// Instead of the original, with a button to switch between them.
    #[default]
    Replace,
    /// The translation on top and the original below.
    Above,
    /// The original on the left and the translation on the right.
    SideBySide,
}

impl TranslationView {
    pub const ALL: [TranslationView; 3] =
        [TranslationView::Replace, TranslationView::Above, TranslationView::SideBySide];

    pub fn label(self) -> &'static str {
        match self {
            TranslationView::Replace => tr("Instead of the original"),
            TranslationView::Above => tr("Above the original"),
            TranslationView::SideBySide => tr("Next to the original"),
        }
    }
}

/// Models of OpenAI offered at first, from the cheapest to the most capable.
pub const TRANSLATION_MODELS: [&str; 4] =
    ["gpt-6-luna", "gpt-6.1-terra", "gpt-6.2-sol", "gpt-6.3-astra"];

/// Translation of received messages (Preferences → Translation). The language is detected with
/// Jev (TypeSafe) and OpenAI translates. The API keys are not here but in the keyring.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TranslationConfig {
    /// Ask Jev for the language of the messages that are opened. This sends it their beginning.
    pub enabled: bool,
    /// Model used by the button, as OpenAI calls it.
    pub model: String,
    /// Models to choose from. Any name can be added.
    pub models: Vec<String>,
    pub view: TranslationView,
}

impl Default for TranslationConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            model: TRANSLATION_MODELS[0].into(),
            models: TRANSLATION_MODELS.map(String::from).to_vec(),
            view: TranslationView::Replace,
        }
    }
}

impl TranslationConfig {
    /// Without blanks or repeated names, and with the chosen model among those of the list.
    fn clamp(&mut self) {
        let mut models: Vec<String> = Vec::new();
        for m in std::mem::take(&mut self.models) {
            let m = m.trim();
            if !m.is_empty() && !models.iter().any(|x| x == m) {
                models.push(m.into());
            }
        }
        self.model = self.model.trim().to_string();
        if self.model.is_empty() {
            self.model = models.first().map_or(TRANSLATION_MODELS[0], String::as_str).into();
        }
        if !models.contains(&self.model) {
            models.push(self.model.clone());
        }
        self.models = models;
    }
}

/// Where the devices of the user leave what they share.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SyncPlace {
    /// A folder of a mail account.
    #[default]
    Mail,
    /// A folder on disk that another program syncs (Nextcloud, Dropbox, Syncthing...).
    Folder,
    /// The bucket of `[storage]`.
    S3,
}

/// Same settings, rules, templates... on all the user's devices (Preferences → Devices). It is
/// different on each device: it never syncs. The code that encrypts everything is in the keyring.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeviceSyncConfig {
    pub enabled: bool,
    /// How the other devices call this one.
    pub device_name: String,
    pub place: SyncPlace,
    /// Address of the mail account, for `mail`.
    pub account: String,
    /// Path of the folder, for `folder`.
    pub folder: String,
    /// Minutes between checks for changes from other devices (0 = only by hand).
    pub minutes: u32,
    /// What to sync: settings and look.
    pub settings: bool,
    /// Signatures, aliases, templates, text blocks, rules, notification rules, labels, virtual
    /// folders and snoozed messages.
    pub mail: bool,
    /// Calendars and tasks that are not on any server.
    pub calendar: bool,
    /// Contact groups, and address books that are not on any server.
    pub contacts: bool,
    /// Notes and their groups.
    pub notes: bool,
    /// News subscriptions.
    pub news: bool,
    /// What the junk mail filter has learned.
    pub junk: bool,
}

impl Default for DeviceSyncConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            device_name: String::new(),
            place: SyncPlace::Mail,
            account: String::new(),
            folder: String::new(),
            minutes: 5,
            settings: true,
            mail: true,
            calendar: true,
            contacts: true,
            notes: true,
            news: true,
            junk: true,
        }
    }
}

/// Read receipts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReceiptsConfig {
    /// New messages ask for one, unless it is turned off in the composer.
    pub request: bool,
    /// What to do when a received message asks for one.
    pub answer: ReceiptPolicy,
}

/// What to do when someone asks for a read receipt. None is ever sent without asking the user.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReceiptPolicy {
    /// Ask the user each time.
    #[default]
    Ask,
    /// Never send them, nor mention that one was asked for.
    Never,
}

/// Automatic backups.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BackupConfig {
    /// Make backups on its own, while Rustlook is open.
    pub auto: bool,
    /// Folder where they are left. Empty: none has been chosen, so none are made.
    pub folder: String,
    /// Days between backups.
    pub every_days: u32,
    /// How many are kept: the oldest ones are deleted.
    pub keep: u32,
}

impl Default for BackupConfig {
    fn default() -> Self {
        Self { auto: false, folder: String::new(), every_days: 1, keep: 7 }
    }
}

/// What happens when the window is closed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BackgroundConfig {
    /// Keep running without the window, so that notifications arrive.
    pub keep_running: bool,
    /// Say so the next time the window is closed (turned off once said).
    pub explain: bool,
    /// Show how many unread messages the inboxes have: in the Dock on macOS and in the icon next
    /// to the clock on Windows and KDE Plasma.
    pub unread_badge: bool,
}

impl Default for BackgroundConfig {
    fn default() -> Self {
        Self { keep_running: true, explain: true, unread_badge: true }
    }
}

/// Snoozed messages. The hours of "tomorrow morning" and the like are those of `send_later`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SnoozeConfig {
    /// Mark them as unread when they come back.
    pub mark_unread: bool,
    /// Desktop notification when they come back.
    pub notify: bool,
}

impl Default for SnoozeConfig {
    fn default() -> Self {
        Self { mark_unread: true, notify: true }
    }
}

/// Spelling checker of the composer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpellingConfig {
    /// Underline misspelled words while writing.
    pub enabled: bool,
    /// Dictionaries to use at once (`es_ES`, `en_US`...). Empty: the system's language.
    pub languages: Vec<String>,
    /// Words the user has added to the dictionary.
    pub words: Vec<String>,
}

impl Default for SpellingConfig {
    fn default() -> Self {
        Self { enabled: true, languages: Vec::new(), words: Vec::new() }
    }
}

/// Keyboard shortcuts (Preferences → Keyboard).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeyboardConfig {
    /// Changed shortcuts, by command: `mail-reply = "<Control>r"`. Empty: no key. Commands
    /// that are not here use their default key.
    pub shortcuts: std::collections::BTreeMap<String, String>,
}

/// Look: theme, density and font (Preferences → Appearance).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceConfig {
    pub theme: Theme,
    pub density: Density,
    /// Interface font family. Empty: the system one.
    pub font_family: String,
    /// Font size, as a % of the system size.
    pub font_scale: u32,
    /// Show plain-text messages in a fixed-width font.
    pub monospace_plain: bool,
    /// Darken HTML messages when the theme is dark.
    pub dark_messages: bool,
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            theme: Theme::System,
            density: Density::Normal,
            font_family: String::new(),
            font_scale: 100,
            monospace_plain: false,
            dark_messages: true,
        }
    }
}

/// Colour theme.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    /// Whatever the desktop says (GNOME: light or dark style).
    #[default]
    System,
    Light,
    Dark,
}

impl Theme {
    pub const ALL: [Theme; 3] = [Theme::System, Theme::Light, Theme::Dark];

    pub fn label(self) -> &'static str {
        match self {
            Theme::System => tr("System default"),
            Theme::Light => tr("Light"),
            Theme::Dark => tr("Dark"),
        }
    }
}

/// Space between rows and controls (like Thunderbird's density).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Density {
    Compact,
    #[default]
    Normal,
    Touch,
}

impl Density {
    pub const ALL: [Density; 3] = [Density::Compact, Density::Normal, Density::Touch];

    pub fn label(self) -> &'static str {
        match self {
            Density::Compact => tr("Compact"),
            Density::Normal => "Normal",
            Density::Touch => tr("Touch (roomy)"),
        }
    }
}

/// Look of the main window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ViewConfig {
    pub layout: Layout,
    /// Pictures (or initials) of the people in the list and in the open message.
    pub avatars: bool,
    /// Width of the folders, in pixels (0 = automatic). Like the two below, it changes when the
    /// dividers between the panes are moved.
    pub folders_width: u32,
    /// Width of the message list with three columns, in pixels (0 = automatic).
    pub list_width: u32,
    /// Height of the message list when the message is below, in percent (0 = automatic).
    pub list_height: u32,
}

impl Default for ViewConfig {
    fn default() -> Self {
        Self {
            layout: Layout::default(),
            avatars: true,
            folders_width: 0,
            list_width: 0,
            list_height: 0,
        }
    }
}

/// Layout of the mail panes (as in Thunderbird).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Layout {
    /// Folders on the left; list on top and message below.
    Classic,
    /// Folders and list on top; message below, full width.
    Wide,
    /// Three columns: folders, list and message.
    #[default]
    Vertical,
}

impl Layout {
    pub const ALL: [Layout; 3] = [Layout::Classic, Layout::Wide, Layout::Vertical];

    pub fn label(self) -> &'static str {
        match self {
            Layout::Classic => tr("Classic"),
            Layout::Wide => tr("Wide"),
            Layout::Vertical => tr("Vertical (three columns)"),
        }
    }
}

/// Mail synchronisation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MailConfig {
    /// Minutes between automatic syncs (0 = manual only).
    pub sync_minutes: u32,
    /// Instant new mail (IMAP IDLE), and a look at the other folders every minute.
    pub idle: bool,
    /// Messages shown per folder or search.
    pub page_size: u32,
}

impl Default for MailConfig {
    fn default() -> Self {
        Self { sync_minutes: 5, idle: true, page_size: 200 }
    }
}

/// What to open when the open message is deleted, archived, moved or snoozed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AfterRemoving {
    /// The one below in the list or, if it was the last one, the one above.
    #[default]
    Next,
    /// The one above in the list or, if it was the first one, the one below.
    Previous,
    /// None: the reader stays empty.
    Nothing,
}

impl AfterRemoving {
    pub const ALL: [AfterRemoving; 3] =
        [AfterRemoving::Next, AfterRemoving::Previous, AfterRemoving::Nothing];

    pub fn label(self) -> &'static str {
        match self {
            AfterRemoving::Next => tr("Open the next one"),
            AfterRemoving::Previous => tr("Open the previous one"),
            AfterRemoving::Nothing => tr("Open nothing"),
        }
    }
}

/// Reading messages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReadingConfig {
    /// Mark as read on open.
    pub mark_read_on_open: bool,
    /// Show the HTML version if there is one (otherwise, the text).
    pub prefer_html: bool,
    /// Load remote images (lets the sender know the message was opened).
    pub remote_images: bool,
    /// Warn when a message looks like phishing or its sender seems forged.
    pub phishing_warnings: bool,
    /// Download the list of dangerous sites once a day, to mark the links that go to them.
    pub dangerous_sites: bool,
    /// What to open when the open message leaves the list.
    pub after_removing: AfterRemoving,
}

impl Default for ReadingConfig {
    fn default() -> Self {
        Self {
            mark_read_on_open: true,
            prefer_html: true,
            remote_images: false,
            phishing_warnings: true,
            dangerous_sites: true,
            after_removing: AfterRemoving::default(),
        }
    }
}

/// Conversation threads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThreadsConfig {
    /// Group the message list by conversation.
    pub enabled: bool,
    /// Also join messages with the same subject even if they carry no threading headers.
    pub by_subject: bool,
    /// Show messages from other folders (e.g. Sent) in the conversation.
    pub other_folders: bool,
    /// Conversation order in the reader: newest on top.
    pub newest_first: bool,
    /// Nested view: each thread expands in the list as a reply tree.
    pub nested: bool,
    /// Threads expanded in the list from the start; otherwise, collapsed.
    pub expanded: bool,
}

impl Default for ThreadsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            by_subject: false,
            other_folders: true,
            newest_first: false,
            nested: true,
            expanded: false,
        }
    }
}

/// Composing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ComposeConfig {
    /// Seconds between automatic draft saves (0 = no autosave).
    pub autosave_seconds: u32,
    /// Contacts suggested while typing recipients.
    pub suggestions: u32,
    /// Name the program and its version in sent messages (`User-Agent` header).
    pub user_agent: bool,
    /// Warn when sending a message that mentions an attachment and has none.
    pub attachment_reminder: bool,
    /// Words that mention an attachment (see [`crate::attachment_reminder::mention`]).
    pub attachment_words: String,
    pub format: ComposeFormat,
    /// Keep the formatting of the original message when replying and forwarding.
    pub keep_original_format: bool,
}

impl ComposeConfig {
    /// Replies and forwards with an HTML version of the original?
    pub fn quotes_html(&self) -> bool {
        self.keep_original_format && self.format != ComposeFormat::Plain
    }
}

/// Format of the messages written.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ComposeFormat {
    /// HTML only if the message has any formatting.
    #[default]
    Auto,
    /// HTML always.
    Html,
    /// Plain text always: the composer has no formatting bar.
    Plain,
}

impl ComposeFormat {
    pub const ALL: [ComposeFormat; 3] =
        [ComposeFormat::Auto, ComposeFormat::Html, ComposeFormat::Plain];

    pub fn label(self) -> &'static str {
        match self {
            ComposeFormat::Auto => tr("HTML if there is any formatting"),
            ComposeFormat::Html => tr("Always HTML"),
            ComposeFormat::Plain => tr("Always plain text"),
        }
    }
}

impl Default for ComposeConfig {
    fn default() -> Self {
        Self {
            autosave_seconds: 30,
            suggestions: 6,
            user_agent: true,
            attachment_reminder: true,
            attachment_words: crate::attachment_reminder::DEFAULT_WORDS.into(),
            format: ComposeFormat::Auto,
            keep_original_format: true,
        }
    }
}

/// New mail notifications.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationConfig {
    pub enabled: bool,
    /// Only if the window is not active.
    pub only_when_inactive: bool,
}

impl Default for NotificationConfig {
    fn default() -> Self {
        Self { enabled: true, only_when_inactive: true }
    }
}

/// Calendar and contacts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CalendarConfig {
    /// Minutes between CalDAV/CardDAV/Graph syncs (0 = manual only).
    pub sync_minutes: u32,
    /// Upload the changes at once and ask the servers every minute.
    pub instant: bool,
    /// Days shown in the agenda, starting from the selected one.
    pub agenda_days: u32,
    /// View used last.
    pub view: CalendarMode,
    /// First day in the week view.
    pub week_start: WeekStart,
    /// Hour (0-23) at the top of the day and week views when they are opened.
    pub day_start_hour: u32,
    /// Notify before the events.
    pub reminders: bool,
    /// Also notify about events that do not say when.
    pub default_reminder: bool,
    /// Minutes before those events.
    pub reminder_minutes: u32,
    /// Hour (0-23) of the notice for those that last all day, on the day itself.
    pub all_day_reminder_hour: u32,
    /// If the same was changed here and on the server, which one is used. The other is kept to
    /// be reviewed.
    pub conflicts: crate::ConflictPolicy,
}

impl Default for CalendarConfig {
    fn default() -> Self {
        Self {
            sync_minutes: 5,
            instant: true,
            agenda_days: 7,
            view: CalendarMode::default(),
            week_start: WeekStart::default(),
            day_start_hour: 8,
            reminders: true,
            default_reminder: true,
            reminder_minutes: 15,
            all_day_reminder_hour: 9,
            conflicts: crate::ConflictPolicy::Newest,
        }
    }
}

/// How the calendar shows the events.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CalendarMode {
    /// List by days.
    #[default]
    Agenda,
    /// Hour grid with seven days.
    Week,
    /// Hour grid with one day.
    Day,
}

impl CalendarMode {
    pub const ALL: [CalendarMode; 3] =
        [CalendarMode::Agenda, CalendarMode::Week, CalendarMode::Day];

    pub fn label(self) -> &'static str {
        match self {
            CalendarMode::Agenda => tr("Agenda"),
            CalendarMode::Week => tr("Week"),
            CalendarMode::Day => tr("Day"),
        }
    }
}

/// First day of the week.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WeekStart {
    #[default]
    Monday,
    Saturday,
    Sunday,
}

impl WeekStart {
    pub const ALL: [WeekStart; 3] = [WeekStart::Monday, WeekStart::Saturday, WeekStart::Sunday];

    pub fn weekday(self) -> chrono::Weekday {
        match self {
            WeekStart::Monday => chrono::Weekday::Mon,
            WeekStart::Saturday => chrono::Weekday::Sat,
            WeekStart::Sunday => chrono::Weekday::Sun,
        }
    }
}

/// Task list order.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskSort {
    /// Earliest due first; those without a date go last.
    #[default]
    Due,
    /// High priority first.
    Priority,
    /// By title.
    Title,
}

/// Tasks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TasksConfig {
    /// Also show completed or cancelled tasks.
    pub show_completed: bool,
    /// Show tasks with a due date in the agenda.
    pub show_in_calendar: bool,
    pub sort: TaskSort,
    /// Priority of new tasks (0 none, 1 high, 5 medium, 9 low).
    pub default_priority: u8,
    /// Notify when a task is due.
    pub notify_due: bool,
    /// Delete tasks completed more than this many days ago (0 = never delete them).
    pub purge_completed_days: u32,
}

impl Default for TasksConfig {
    fn default() -> Self {
        Self {
            show_completed: false,
            show_in_calendar: true,
            sort: TaskSort::Due,
            default_priority: 0,
            notify_due: true,
            purge_completed_days: 0,
        }
    }
}

/// Order of the notes. The pinned ones always go first.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoteSort {
    /// Last changed first.
    #[default]
    Changed,
    /// Newest first.
    Created,
    /// By title.
    Title,
}

/// Notes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotesConfig {
    pub sort: NoteSort,
    /// Colour of new notes (`#rrggbb`).
    pub color: String,
}

impl Default for NotesConfig {
    fn default() -> Self {
        Self { sort: NoteSort::Changed, color: crate::NOTE_COLORS[0].1.into() }
    }
}

/// Local auto-reply (IMAP accounts).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoReplyConfig {
    /// Days before replying to the same sender again.
    pub repeat_days: u32,
}

impl Default for AutoReplyConfig {
    fn default() -> Self {
        Self { repeat_days: 4 }
    }
}

/// Labels and virtual folders.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LabelsConfig {
    /// Store labels on the server as IMAP keywords (visible in Thunderbird and other programs).
    /// Otherwise they stay on this computer only.
    pub sync_to_server: bool,
    /// Show each message's labels in the list.
    pub show_in_list: bool,
    /// Show virtual folders in the sidebar.
    pub show_virtual_folders: bool,
    /// Count the unread messages of each virtual folder.
    pub virtual_unread_counts: bool,
}

impl Default for LabelsConfig {
    fn default() -> Self {
        Self {
            sync_to_server: true,
            show_in_list: true,
            show_virtual_folders: true,
            virtual_unread_counts: true,
        }
    }
}

/// Junk mail filter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpamConfig {
    /// Check new mail in the inbox.
    pub enabled: bool,
    /// Score (0-100) from which a message is spam.
    pub threshold: u32,
    /// Messages of each class that must be marked before the filter decides.
    pub min_trained: u32,
    /// Trust the server's mark (`X-Spam-Flag: YES`).
    pub trust_server: bool,
    /// Mark as read whatever is moved to Junk.
    pub mark_read: bool,
}

impl Default for SpamConfig {
    fn default() -> Self {
        Self { enabled: true, threshold: 90, min_trained: 10, trust_server: true, mark_read: false }
    }
}

/// How the archive is split into subfolders (like Thunderbird).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ArchiveGranularity {
    /// Everything in the archive folder.
    Single,
    /// One subfolder per year (`Archive/2025`).
    #[default]
    Yearly,
    /// By year and month (`Archive/2025/2025-03`).
    Monthly,
}

/// Message archiving: the Archive button and automatic archiving by date.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ArchiveConfig {
    /// Subfolders by message date (also applies to the Archive button).
    pub granularity: ArchiveGranularity,
    /// Automatically archive old messages on every sync.
    pub auto: bool,
    /// Age in days from which messages are archived.
    pub older_than_days: u32,
    /// Folders to check: inbox, sent and your own (without a role).
    pub inbox: bool,
    pub sent: bool,
    pub other_folders: bool,
    /// Do not archive unread messages.
    pub keep_unread: bool,
    /// Do not archive starred messages.
    pub keep_flagged: bool,
}

impl Default for ArchiveConfig {
    fn default() -> Self {
        Self {
            granularity: ArchiveGranularity::Yearly,
            auto: false,
            older_than_days: 180,
            inbox: true,
            sent: false,
            other_folders: false,
            keep_unread: true,
            keep_flagged: true,
        }
    }
}

/// Import mail from Thunderbird (mbox) and Outlook (PST).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ImportConfig {
    /// Account folder under which imported mail is created (empty: at the root).
    pub root_folder: String,
    /// Do not upload again messages whose Message-ID is already in the account.
    pub skip_duplicates: bool,
    /// Keep read, answered, starred and Thunderbird's labels.
    pub keep_flags: bool,
    /// Skip deleted messages the source program had not compacted yet.
    pub skip_deleted: bool,
    /// Program that converts PST to mbox (pst-utils package).
    pub readpst: String,
}

impl Default for ImportConfig {
    fn default() -> Self {
        Self {
            root_folder: tr("Imported").into(),
            skip_duplicates: true,
            keep_flags: true,
            skip_deleted: true,
            readpst: "readpst".into(),
        }
    }
}

/// Send later (and undo send).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SendLaterConfig {
    /// Seconds during which a send can be undone (0 = sent immediately).
    pub undo_seconds: u32,
    /// Hour (0-23) for the "tomorrow morning" and "Monday" shortcuts.
    pub morning_hour: u32,
    /// Hour (0-23) for the "this afternoon" shortcut.
    pub afternoon_hour: u32,
    /// Attempts for a failing scheduled message before giving up on it.
    pub max_attempts: u32,
    /// Show a notification when a scheduled message is sent (or fails).
    pub notify: bool,
}

impl Default for SendLaterConfig {
    fn default() -> Self {
        Self { undo_seconds: 0, morning_hour: 8, afternoon_hour: 16, max_attempts: 5, notify: true }
    }
}

/// Follow-up reminders ("remind me if nobody replies").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FollowUpConfig {
    /// Days suggested by the composer.
    pub default_days: u32,
    /// Star the sent message when it falls due without a reply.
    pub flag_when_due: bool,
    /// Desktop notification when it falls due.
    pub notify: bool,
    /// Days that answered or dismissed follow-ups are kept.
    pub keep_done_days: u32,
}

impl Default for FollowUpConfig {
    fn default() -> Self {
        Self { default_days: 3, flag_when_due: true, notify: true, keep_done_days: 30 }
    }
}

/// How a news item is opened.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeedOpen {
    /// The summary or content carried by the feed (without JavaScript).
    #[default]
    Summary,
    /// The item's web page.
    WebPage,
}

/// News (RSS/Atom).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FeedsConfig {
    /// Minutes between checks (0 = manual only). Each feed can have its own.
    pub update_minutes: u32,
    /// Check feeds at startup.
    pub check_on_start: bool,
    /// Days that news items are kept (0 = forever). Starred ones never expire.
    pub keep_days: u32,
    /// Do not expire items that have not been read.
    pub keep_unread: bool,
    /// Maximum items per feed (0 = no limit). Starred ones do not count.
    pub max_items: u32,
    pub open_as: FeedOpen,
    /// Load images in news items.
    pub remote_images: bool,
    /// Mark as read on open.
    pub mark_read_on_open: bool,
    /// Desktop notification when news arrives.
    pub notify: bool,
}

impl Default for FeedsConfig {
    fn default() -> Self {
        Self {
            update_minutes: 100,
            check_on_start: true,
            keep_days: 0,
            keep_unread: true,
            max_items: 500,
            open_as: FeedOpen::Summary,
            remote_images: true,
            mark_read_on_open: true,
            notify: false,
        }
    }
}

/// How links to shared files are made.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LinkKind {
    /// Signed link: the bucket stays private and the link expires (7 days at most).
    #[default]
    Signed,
    /// `public_url` plus the file's path: it does not expire, but the bucket (or its shared
    /// folder) must be readable by anyone who has the address.
    Public,
}

/// S3-compatible storage for attachments (Preferences → Storage). The secret key is not here
/// but in the keyring.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StorageConfig {
    pub enabled: bool,
    /// Server address, without the bucket.
    pub endpoint: String,
    /// Empty: `us-east-1`.
    pub region: String,
    pub bucket: String,
    pub access_key: String,
    /// `server/bucket/file` instead of `bucket.server/file`.
    pub path_style: bool,
    /// Folder of the bucket that Rustlook uses. Empty: the root.
    pub prefix: String,
    /// Upload the attachments of synced mail to the bucket.
    pub store_attachments: bool,
    /// Attachments smaller than this stay on the computer only.
    pub min_attachment_kb: u32,
    /// Also keep uploaded attachments on this computer (needed to open them offline).
    pub keep_local: bool,
    pub link: LinkKind,
    /// Days that a signed link works, counted from sending.
    pub link_days: u32,
    /// Base address of public links.
    pub public_url: String,
    /// Offer a link when attaching files from this size (0 = never).
    pub suggest_link_mb: u32,
    /// Delete shared files this many days after uploading them (0 = never).
    pub delete_shared_days: u32,
    /// Encrypt attachments before uploading them. Shared files never are: whoever gets the link
    /// has to be able to open them.
    pub encrypt_attachments: bool,
}

impl StorageConfig {
    /// Whether both are the same bucket of the same server, however they get in.
    pub fn same_bucket(&self, other: &Self) -> bool {
        fn server(c: &StorageConfig) -> String {
            let e = c.endpoint.trim().to_lowercase();
            let e = e.split_once("://").map_or(e.as_str(), |(_, rest)| rest);
            e.trim_end_matches('/').to_string()
        }
        server(self) == server(other) && self.bucket.trim() == other.bucket.trim()
    }

    /// These settings, but with the bucket of `other`: where it is and how to get in.
    pub fn with_bucket_of(&self, other: &Self) -> Self {
        let o = other.clone();
        Self {
            endpoint: o.endpoint,
            region: o.region,
            bucket: o.bucket,
            access_key: o.access_key,
            path_style: o.path_style,
            prefix: o.prefix,
            public_url: o.public_url,
            ..self.clone()
        }
    }
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            endpoint: String::new(),
            region: String::new(),
            bucket: String::new(),
            access_key: String::new(),
            path_style: true,
            prefix: "rustlook".into(),
            store_attachments: false,
            min_attachment_kb: 100,
            keep_local: true,
            link: LinkKind::Signed,
            link_days: 7,
            public_url: String::new(),
            suggest_link_mb: 10,
            delete_shared_days: 0,
            encrypt_attachments: true,
        }
    }
}

impl StorageConfig {
    /// `prefix` ready to put before a file: empty or ending in `/`.
    pub fn key_prefix(&self) -> String {
        match self.prefix.trim().trim_matches('/') {
            "" => String::new(),
            p => format!("{p}/"),
        }
    }
}

impl Config {
    /// Fixes out-of-range values (e.g. edited by hand).
    pub fn clamped(mut self) -> Self {
        self.mail.sync_minutes = self.mail.sync_minutes.min(24 * 60);
        self.mail.page_size = self.mail.page_size.clamp(50, 5000);
        self.compose.autosave_seconds = self.compose.autosave_seconds.min(600);
        self.compose.suggestions = self.compose.suggestions.clamp(1, 20);
        self.compose.attachment_words = self.compose.attachment_words.trim().to_string();
        if self.compose.attachment_words.is_empty() {
            self.compose.attachment_words = ComposeConfig::default().attachment_words;
        }
        self.calendar.sync_minutes = self.calendar.sync_minutes.min(24 * 60);
        self.calendar.agenda_days = self.calendar.agenda_days.clamp(1, 60);
        self.calendar.day_start_hour = self.calendar.day_start_hour.min(23);
        self.calendar.reminder_minutes =
            self.calendar.reminder_minutes.min(crate::MAX_REMINDER_MINUTES as u32);
        self.calendar.all_day_reminder_hour = self.calendar.all_day_reminder_hour.min(23);
        self.tasks.default_priority = self.tasks.default_priority.min(9);
        self.tasks.purge_completed_days = self.tasks.purge_completed_days.min(3650);
        if !crate::valid_color(&self.notes.color) {
            self.notes.color = NotesConfig::default().color;
        }
        self.autoreply.repeat_days = self.autoreply.repeat_days.clamp(1, 60);
        self.spam.threshold = self.spam.threshold.clamp(50, 99);
        self.spam.min_trained = self.spam.min_trained.clamp(1, 1000);
        self.archive.older_than_days = self.archive.older_than_days.clamp(1, 3650);
        self.import.root_folder = self.import.root_folder.trim().to_string();
        if self.import.readpst.trim().is_empty() {
            self.import.readpst = ImportConfig::default().readpst;
        }
        self.send_later.undo_seconds = self.send_later.undo_seconds.min(60);
        self.send_later.morning_hour = self.send_later.morning_hour.min(23);
        self.send_later.afternoon_hour = self.send_later.afternoon_hour.min(23);
        self.send_later.max_attempts = self.send_later.max_attempts.clamp(1, 50);
        self.follow_up.default_days = self.follow_up.default_days.clamp(1, 365);
        self.follow_up.keep_done_days = self.follow_up.keep_done_days.min(3650);
        self.appearance.font_scale = self.appearance.font_scale.clamp(75, 200);
        self.appearance.font_family = self.appearance.font_family.trim().to_string();
        self.view.folders_width = self.view.folders_width.min(10_000);
        self.view.list_width = self.view.list_width.min(10_000);
        self.view.list_height = self.view.list_height.min(100);
        if self.feeds.update_minutes > 0 {
            self.feeds.update_minutes = self.feeds.update_minutes.clamp(5, 7 * 24 * 60);
        }
        self.feeds.keep_days = self.feeds.keep_days.min(3650);
        self.feeds.max_items = self.feeds.max_items.min(100_000);
        self.device_sync.minutes = self.device_sync.minutes.min(24 * 60);
        let s = &mut self.storage;
        for text in [
            &mut s.endpoint,
            &mut s.region,
            &mut s.bucket,
            &mut s.access_key,
            &mut s.prefix,
            &mut s.public_url,
        ] {
            *text = text.trim().to_string();
        }
        s.min_attachment_kb = s.min_attachment_kb.min(1024 * 1024);
        s.link_days = s.link_days.clamp(1, 7);
        s.suggest_link_mb = s.suggest_link_mb.min(5 * 1024);
        s.delete_shared_days = s.delete_shared_days.min(3650);
        self.backup.folder = self.backup.folder.trim().to_string();
        self.backup.every_days = self.backup.every_days.clamp(1, 365);
        self.backup.keep = self.backup.keep.clamp(1, 100);
        self.translation.clamp();
        self
    }
}

/// OAuth client credentials. Empty: the ones built in at compile time are used, if any
/// (variables `RUSTLOOK_GOOGLE_CLIENT_ID`, `RUSTLOOK_GOOGLE_CLIENT_SECRET` and
/// `RUSTLOOK_MICROSOFT_CLIENT_ID`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OAuthConfig {
    pub google: OAuthApp,
    pub microsoft: OAuthApp,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OAuthApp {
    pub client_id: String,
    pub client_secret: String,
}

impl OAuthConfig {
    /// Effective client ID and secret of the provider (`None` if there is no client ID).
    pub fn app(&self, provider: crate::OAuthProvider) -> Option<OAuthApp> {
        use crate::OAuthProvider::*;
        let (conf, id, secret) = match provider {
            Google => (
                &self.google,
                option_env!("RUSTLOOK_GOOGLE_CLIENT_ID"),
                option_env!("RUSTLOOK_GOOGLE_CLIENT_SECRET"),
            ),
            Microsoft => (&self.microsoft, option_env!("RUSTLOOK_MICROSOFT_CLIENT_ID"), None),
        };
        if !conf.client_id.trim().is_empty() {
            return Some(conf.clone());
        }
        let id = id.filter(|s| !s.is_empty())?;
        Some(OAuthApp { client_id: id.into(), client_secret: secret.unwrap_or_default().into() })
    }
}

/// REST API exposure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ApiConfig {
    pub enabled: bool,
    /// `false` (default): 127.0.0.1 only. `true`: listens on `bind`, with a mandatory token.
    pub network: bool,
    pub bind: IpAddr,
    pub port: u16,
}

impl Default for ApiConfig {
    fn default() -> Self {
        Self { enabled: true, network: false, bind: IpAddr::V4(Ipv4Addr::UNSPECIFIED), port: 8765 }
    }
}

impl ApiConfig {
    /// Effective address: in local mode always 127.0.0.1, whatever `bind` says.
    pub fn listen_addr(&self) -> SocketAddr {
        let ip = if self.network { self.bind } else { IpAddr::V4(Ipv4Addr::LOCALHOST) };
        SocketAddr::new(ip, self.port)
    }

    /// In network mode token authentication is mandatory.
    pub fn requires_token(&self) -> bool {
        self.network
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_by_default() {
        let c = ApiConfig::default();
        assert_eq!(c.listen_addr(), "127.0.0.1:8765".parse().unwrap());
        assert!(!c.requires_token());
    }

    #[test]
    fn oauth_app_from_config() {
        let mut c = OAuthConfig::default();
        c.google.client_id = "gid".into();
        c.google.client_secret = "gsec".into();
        let g = c.app(crate::OAuthProvider::Google).unwrap();
        assert_eq!((g.client_id.as_str(), g.client_secret.as_str()), ("gid", "gsec"));
        if option_env!("RUSTLOOK_MICROSOFT_CLIENT_ID").is_none() {
            assert_eq!(c.app(crate::OAuthProvider::Microsoft), None);
        }
    }

    #[test]
    fn layout_in_toml() {
        let c: Config =
            serde_json::from_value(serde_json::json!({"view": {"layout": "wide"}})).unwrap();
        assert_eq!(c.view.layout, Layout::Wide);
        assert!(c.view.avatars, "shown unless they are turned off");
        let d = serde_json::to_value(Config::default()).unwrap();
        assert_eq!(d["view"]["layout"], "vertical");
    }

    #[test]
    fn shortcuts_in_toml() {
        let c: Config = serde_json::from_value(
            serde_json::json!({"keyboard": {"shortcuts": {"mail-reply": "r", "search": ""}}}),
        )
        .unwrap();
        assert_eq!(c.keyboard.shortcuts["mail-reply"], "r");
        assert_eq!(c.keyboard.shortcuts["search"], "");
        assert!(Config::default().keyboard.shortcuts.is_empty());
    }

    #[test]
    fn old_files_and_ranges() {
        // An older config.toml (only [api]) gives the default values for the rest.
        let c: Config = serde_json::from_value(serde_json::json!({"api": {"port": 9000}})).unwrap();
        assert_eq!(c.api.port, 9000);
        assert_eq!(c.mail, MailConfig::default());
        assert_eq!(c.background, BackgroundConfig::default());
        let mut c = Config::default();
        c.mail.page_size = 1;
        c.calendar.agenda_days = 999;
        let c = c.clamped();
        assert_eq!((c.mail.page_size, c.calendar.agenda_days), (50, 60));
        let old: CalendarConfig =
            serde_json::from_value(serde_json::json!({"agenda_days": 3, "week_start": "sunday"}))
                .unwrap();
        assert_eq!((old.view, old.day_start_hour), (CalendarMode::Agenda, 8));
        assert_eq!(old.week_start.weekday(), chrono::Weekday::Sun);
        assert_eq!(c.spam, SpamConfig::default());
        assert_eq!(c.import, ImportConfig::default());
        let mut c = Config::default();
        c.spam.threshold = 10;
        assert_eq!(c.clamped().spam.threshold, 50);
        let notes = NotesConfig { color: "red".into(), sort: NoteSort::Title };
        let c = Config { notes, ..Default::default() }.clamped();
        assert_eq!((c.notes.sort, c.notes.color.as_str()), (NoteSort::Title, "#fff1a1"));
        assert_eq!(Config::default().tasks, TasksConfig::default());
        let t: TasksConfig =
            serde_json::from_value(serde_json::json!({"sort": "priority", "default_priority": 42}))
                .unwrap();
        let c = Config { tasks: t, ..Default::default() }.clamped();
        assert_eq!((c.tasks.sort, c.tasks.default_priority), (TaskSort::Priority, 9));
        let mut c = Config::default();
        c.send_later.undo_seconds = 999;
        c.send_later.morning_hour = 30;
        c.follow_up.default_days = 0;
        let c = c.clamped();
        assert_eq!(
            (c.send_later.undo_seconds, c.send_later.morning_hour, c.follow_up.default_days),
            (60, 23, 1)
        );
        let mut c = Config::default();
        c.feeds.update_minutes = 1;
        assert_eq!(c.clamped().feeds.update_minutes, 5);
        let c: Config =
            serde_json::from_value(serde_json::json!({"feeds": {"open_as": "web_page"}})).unwrap();
        assert_eq!((c.feeds.open_as, c.feeds.max_items), (FeedOpen::WebPage, 500));
    }

    #[test]
    fn appearance_in_toml() {
        let c: Config = serde_json::from_value(serde_json::json!({
            "appearance": {"theme": "dark", "density": "compact", "font_scale": 500}
        }))
        .unwrap();
        let a = c.clamped().appearance;
        assert_eq!((a.theme, a.density, a.font_scale), (Theme::Dark, Density::Compact, 200));
        assert!(a.dark_messages && a.font_family.is_empty());
        let d = serde_json::to_value(Config::default()).unwrap();
        assert_eq!(d["appearance"]["theme"], "system");
        assert_eq!(d["appearance"]["density"], "normal");
    }

    #[test]
    fn storage_clamped() {
        let mut c = Config::default();
        assert!(!c.storage.enabled && !c.storage.store_attachments && c.storage.keep_local);
        assert!(c.storage.encrypt_attachments);
        c.storage.link_days = 30;
        c.storage.bucket = " correo ".into();
        c.storage.prefix = "/a/b/".into();
        let s = c.clamped().storage;
        assert_eq!((s.link_days, s.bucket.as_str()), (7, "correo"));
        assert_eq!(s.key_prefix(), "a/b/");
        assert_eq!(StorageConfig { prefix: "/".into(), ..s }.key_prefix(), "");
    }

    #[test]
    fn spelling_in_toml() {
        let c: Config =
            serde_json::from_value(serde_json::json!({"spelling": {"languages": ["es_ES"]}}))
                .unwrap();
        assert!(c.spelling.enabled && c.spelling.words.is_empty());
        assert_eq!(c.spelling.languages, ["es_ES"]);
    }

    #[test]
    fn backup_clamped() {
        let mut c = Config::default();
        assert!(!c.backup.auto);
        (c.backup.every_days, c.backup.keep) = (0, 0);
        let b = c.clamped().backup;
        assert_eq!((b.every_days, b.keep), (1, 1));
    }

    #[test]
    fn translation_models() {
        let c = Config::default();
        assert!(!c.translation.enabled);
        assert_eq!(c.clone().clamped(), c);
        let set = |model: &str, models: &[&str]| {
            let models = models.iter().map(|m| m.to_string()).collect();
            let translation =
                TranslationConfig { model: model.into(), models, ..Default::default() };
            let t = Config { translation, ..Default::default() }.clamped().translation;
            (t.model, t.models.join(","))
        };
        assert_eq!(set(" mine ", &["a", " a", ""]), ("mine".into(), "a,mine".into()));
        assert_eq!(set("", &["b", "a"]), ("b".into(), "b,a".into()));
        assert_eq!(set("", &[]), ("gpt-6-luna".into(), "gpt-6-luna".into()));
    }

    #[test]
    fn archive_clamped() {
        let mut c = Config::default();
        c.archive.older_than_days = 0;
        assert_eq!(c.clamped().archive.older_than_days, 1);
    }

    #[test]
    fn archive_from_file() {
        let c: Config = serde_json::from_value(serde_json::json!({
            "archive": {"auto": true, "granularity": "monthly", "older_than_days": 30}
        }))
        .unwrap();
        assert!(c.archive.auto && c.archive.inbox && c.archive.keep_flagged);
        assert_eq!(c.archive.granularity, ArchiveGranularity::Monthly);
        assert_eq!(c.archive.older_than_days, 30);
        assert_eq!(Config::default().archive.granularity, ArchiveGranularity::Yearly);
    }

    #[test]
    fn network_requires_token() {
        let c = ApiConfig { network: true, ..Default::default() };
        assert_eq!(c.listen_addr(), "0.0.0.0:8765".parse().unwrap());
        assert!(c.requires_token());
    }
}
