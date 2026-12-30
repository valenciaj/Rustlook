// SPDX-License-Identifier: GPL-3.0-or-later
//! Main mail view: folders, message list and reader, in the layout chosen in Preferences
//! (classic, wide or vertical, as in Thunderbird).

mod drag;
mod export;
mod folders;
mod goto;
mod leaving;
mod panes;
mod reply;
mod selection;
mod snooze;

use self::panes::{Divider, Size};
use crate::notifications;
use crate::overflow::OverflowBar;
use crate::run_bg;
use crate::search_filters::{self, FilterBar, FilterForm};
use crate::shortcuts::{self, Command, Scope};
use adw::prelude::*;
use gtk::gio::NotificationPriority;
use gtk::glib;
use rustlook_core::config::Layout;
use rustlook_core::{Account, Folder, FolderRole, Label, MessageSummary, SearchCriteria};
use rustlook_i18n::{msg, tr, trf};

/// Selectable sidebar entry.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Entry {
    /// Inboxes of every account.
    Unified,
    Folder(i64),
    /// Messages with a label, in every account.
    Label(i64),
    /// Virtual folder (saved search).
    Virtual(i64),
    /// Snoozed messages, in every account.
    Snoozed,
}
use rustlook_service::Service;
use rustlook_service::bulk::BulkAction;
use rustlook_service::idle::MailChange;
use rustlook_service::notices::MailNotice;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

/// So that no pane disappears when its divider is moved.
const MIN_PANE_WIDTH: i32 = 180;

struct MailView {
    service: Arc<Service>,
    accounts: RefCell<Vec<Account>>,
    toasts: adw::ToastOverlay,
    folders: gtk::ListBox,
    /// One per sidebar row; `None` on account headers.
    entries: RefCell<Vec<Option<Entry>>>,
    messages: gtk::ListBox,
    /// Message opened by each row (in threads, the first unread one).
    message_rows: RefCell<Vec<MessageSummary>>,
    /// Conversation of each row (of one message if not grouped).
    thread_rows: RefCell<Vec<rustlook_core::Thread>>,
    /// The view itself, for the signals created when loading the list.
    this: RefCell<std::rc::Weak<MailView>>,
    /// Whether threads start expanded (the setting) and which ones the user left the other way.
    expansion: RefCell<crate::thread_view::Expansion>,
    list_page: adw::NavigationPage,
    reader_page: adw::NavigationPage,
    folders_page: adw::NavigationPage,
    /// Headers of folders, list and reader, to place the window buttons.
    headers: [adw::HeaderBar; 3],
    /// Layout currently applied.
    layout: Cell<Option<Layout>>,
    dividers: RefCell<Vec<Rc<Divider>>>,
    reader: gtk::Box,
    current: Cell<Option<Entry>>,
    /// IDLE connection; cut when the view closes (e.g. when editing the account).
    idle_tasks: RefCell<Vec<tokio::task::AbortHandle>>,
    /// What was asked for during a sync, for when it ends.
    sync_queue: RefCell<Vec<MailChange>>,
    sync_button: gtk::Button,
    /// Turns while anything is being done in the background.
    spinner: gtk::Spinner,
    /// How many things are being done.
    tasks: Cell<u32>,
    /// Reply, reply to all and forward.
    reply_buttons: [gtk::Button; 3],
    actions: OverflowBar,
    unread_button: gtk::Button,
    star_button: gtk::Button,
    spam_button: gtk::Button,
    move_menu: gtk::MenuButton,
    label_menu: gtk::MenuButton,
    snooze_menu: gtk::MenuButton,
    /// Last notice with "Undo", to replace it with the next one.
    snooze_toast: RefCell<Option<adw::Toast>>,
    /// Labels of the open message, under the header.
    reader_labels: gtk::Box,
    /// Known labels (to draw the list without a query per row).
    labels: RefCell<Vec<Label>>,
    search: gtk::SearchEntry,
    /// Filters of the search, next to its text.
    filters: Rc<FilterForm>,
    /// What is being filtered, under the search.
    filter_bar: FilterBar,
    current_message: RefCell<Option<(MessageSummary, String)>>,
    /// What the list was showing when the open message was opened.
    opened_from: RefCell<Option<selection::Listed>>,
    /// Several messages at once.
    selection: selection::Selection,
    /// Messages that are being deleted, archived or moved.
    leaving: leaving::Leaving,
}

pub fn build(service: &Arc<Service>) -> gtk::Widget {
    let accounts = service.store().accounts().unwrap_or_default();
    let folders = gtk::ListBox::builder().css_classes(["navigation-sidebar"]).build();
    let messages = gtk::ListBox::builder().css_classes(["navigation-sidebar"]).build();
    let reader = gtk::Box::new(gtk::Orientation::Vertical, 12);
    let sync_button = gtk::Button::builder().icon_name("view-refresh-symbolic").build();
    shortcuts::tooltip(&sync_button, tr("Sync"), Command::Refresh);
    let spinner = gtk::Spinner::builder().spinning(true).visible(false).build();

    let compose_button = gtk::Button::builder().icon_name("document-edit-symbolic").build();
    shortcuts::tooltip(&compose_button, tr("New message"), Command::New);
    let reply_buttons = [
        ("mail-reply-sender-symbolic", tr("Reply"), Command::Reply),
        ("mail-reply-all-symbolic", tr("Reply to all"), Command::ReplyAll),
        ("mail-forward-symbolic", tr("Forward"), Command::Forward),
    ]
    .map(|(icon, text, command)| {
        let button = gtk::Button::builder().icon_name(icon).sensitive(false).build();
        shortcuts::tooltip(&button, text, command);
        button
    });
    let actions = OverflowBar::default();
    actions.set_sensitive(false);
    let archive_button = gtk::Button::builder().icon_name("folder-download-symbolic").build();
    shortcuts::tooltip(&archive_button, tr("Archive message"), Command::Archive);
    let delete_button = gtk::Button::builder().icon_name("user-trash-symbolic").build();
    shortcuts::tooltip(&delete_button, tr("Delete"), Command::Delete);
    let unread_button = gtk::Button::builder().icon_name("mail-unread-symbolic").build();
    shortcuts::tooltip(&unread_button, tr("Mark as unread"), Command::ToggleRead);
    let star_button = gtk::Button::builder().icon_name("non-starred-symbolic").build();
    shortcuts::tooltip(&star_button, tr("Star"), Command::ToggleStar);
    let move_menu = gtk::MenuButton::builder().icon_name("folder-symbolic").build();
    let label_menu = gtk::MenuButton::builder().icon_name("user-bookmarks-symbolic").build();
    shortcuts::tooltip(&move_menu, tr("Move to…"), Command::MoveTo);
    shortcuts::tooltip_with(&label_menu, || {
        let key = |n| shortcuts::label(Command::Label(n));
        if (1..=9).all(|n| key(n) == Some(n.to_string())) {
            tr("Labels (keys 1 to 9)").into()
        } else {
            tr("Labels").into()
        }
    });
    let spam_button = gtk::Button::builder().icon_name("mail-mark-junk-symbolic").build();
    shortcuts::tooltip(&spam_button, tr("Spam"), Command::Spam);
    let snooze_menu = gtk::MenuButton::builder().icon_name(crate::snooze::ICON).build();
    shortcuts::tooltip(&snooze_menu, tr("Snooze"), Command::Snooze);
    for w in [
        archive_button.upcast_ref::<gtk::Widget>(),
        snooze_menu.upcast_ref(),
        delete_button.upcast_ref(),
        spam_button.upcast_ref(),
        move_menu.upcast_ref(),
        label_menu.upcast_ref(),
        unread_button.upcast_ref(),
        star_button.upcast_ref(),
    ] {
        actions.append(w);
    }
    let menu = crate::icons::menu(&[
        ("utilities-terminal-symbolic", tr("Command palette"), "app.palette"),
        ("system-users-symbolic", tr("Accounts"), "app.accounts"),
        ("view-list-bullet-symbolic", tr("Rules"), "app.rules"),
        ("folder-new-symbolic", tr("New folder…"), "app.new-folder"),
        ("document-open-symbolic", tr("Import mail…"), "app.import"),
        (crate::exporter::ICON, tr("Export mail…"), "app.export"),
        ("alarm-symbolic", tr("Scheduled and follow-up"), "app.scheduled"),
        ("preferences-system-symbolic", tr("Preferences"), "app.preferences"),
        ("input-keyboard-symbolic", tr("Keyboard shortcuts"), "app.shortcuts"),
        ("help-about-symbolic", tr("About Rustlook"), "app.about"),
        ("application-exit-symbolic", tr("Quit"), "app.quit"),
    ]);
    let menu_button = gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .tooltip_text(tr("Main menu"))
        .popover(&menu)
        .primary(true)
        .build();
    let folders_header = adw::HeaderBar::new();
    folders_header.pack_end(&menu_button);
    folders_header.pack_end(&compose_button);
    folders_header.pack_start(&sync_button);
    folders_header.pack_start(&spinner);
    let folders_page = adw::NavigationPage::builder()
        .title(match accounts.as_slice() {
            [one] => one.email.clone(),
            _ => "Rustlook".into(),
        })
        .child(&toolbar(&folders_header, &scrolled(&folders)))
        .build();
    let search =
        gtk::SearchEntry::builder().placeholder_text(tr("Search all mail")).hexpand(true).build();
    let save_search = gtk::Button::builder()
        .icon_name("folder-saved-search-symbolic")
        .tooltip_text(tr("Save as virtual folder"))
        .css_classes(["flat"])
        .build();
    let filters = FilterForm::new(&accounts, &[]);
    let filter_button = search_filters::button(&filters);
    let filter_bar = FilterBar::new();
    let search_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    search_box.append(&search);
    search_box.append(&filter_button);
    search_box.append(&save_search);
    let search_area = gtk::Box::new(gtk::Orientation::Vertical, 6);
    search_area.append(&search_box);
    search_area.append(&filter_bar.area);
    let search_bar = gtk::SearchBar::builder().child(&search_area).build();
    search_bar.connect_entry(&search);
    let search_toggle = gtk::ToggleButton::builder().icon_name("system-search-symbolic").build();
    shortcuts::tooltip(&search_toggle, tr("Search"), Command::Search);
    search_toggle
        .bind_property("active", &search_bar, "search-mode-enabled")
        .bidirectional()
        .build();
    let list_header = adw::HeaderBar::new();
    list_header.pack_end(&search_toggle);
    let selection = selection::Selection::new();
    list_header.pack_end(selection.toggle());
    let list_view = adw::ToolbarView::new();
    list_view.add_top_bar(&list_header);
    list_view.add_top_bar(&search_bar);
    list_view.set_content(Some(&scrolled(&messages)));
    list_view.add_bottom_bar(selection.bar());
    let list_page = adw::NavigationPage::builder().title(tr("Mail")).child(&list_view).build();
    // The buttons of the message go in a row of their own, above its subject and sender.
    let message_bar = gtk::Box::builder().css_classes(["toolbar"]).build();
    for b in &reply_buttons {
        message_bar.append(b);
    }
    message_bar.append(&actions);
    let print_button = crate::print::button();
    // Both need an open message.
    reply_buttons[0].bind_property("sensitive", &print_button, "sensitive").sync_create().build();
    message_bar.append(&print_button);
    let reader_header = adw::HeaderBar::new();
    let reader_view = adw::ToolbarView::new();
    reader_view.add_top_bar(&reader_header);
    reader_view.add_top_bar(&message_bar);
    reader_view.set_content(Some(&reader));
    let reader_page =
        adw::NavigationPage::builder().title(tr("Message")).child(&reader_view).build();
    for page in [&folders_page, &list_page, &reader_page] {
        page.set_width_request(MIN_PANE_WIDTH);
    }
    let toasts = adw::ToastOverlay::new();

    let view = Rc::new(MailView {
        service: service.clone(),
        accounts: RefCell::new(accounts),
        toasts: toasts.clone(),
        folders,
        entries: RefCell::default(),
        messages,
        message_rows: RefCell::default(),
        thread_rows: RefCell::default(),
        this: RefCell::default(),
        expansion: RefCell::default(),
        list_page,
        reader_page,
        folders_page,
        headers: [folders_header, list_header, reader_header],
        layout: Cell::new(None),
        dividers: RefCell::default(),
        reader,
        current: Cell::new(None),
        sync_button,
        spinner,
        tasks: Cell::new(0),
        reply_buttons,
        actions,
        unread_button,
        star_button,
        spam_button,
        move_menu,
        label_menu,
        snooze_menu,
        snooze_toast: RefCell::default(),
        reader_labels: gtk::Box::new(gtk::Orientation::Horizontal, 6),
        labels: RefCell::default(),
        search,
        filters,
        filter_bar,
        current_message: RefCell::default(),
        opened_from: RefCell::default(),
        idle_tasks: RefCell::default(),
        sync_queue: RefCell::default(),
        selection,
        leaving: leaving::Leaving::default(),
    });
    *view.this.borrow_mut() = Rc::downgrade(&view);
    view.setup_selection();
    view.setup_drag();
    view.setup_snooze();
    view.setup_folder_menu();
    view.setup_export();
    view.setup_palette();

    {
        let v = view.clone();
        view.folders.connect_row_selected(move |_, row| {
            if let Some(row) = row {
                let entry = v.entries.borrow().get(row.index() as usize).copied().flatten();
                if let Some(entry) = entry {
                    // Reloading the sidebar (e.g. after a sync) selects the same row again:
                    // the search stays.
                    if v.current.replace(Some(entry)) != Some(entry) {
                        v.search.set_text("");
                        v.filters.clear();
                    }
                    v.load_messages();
                }
            }
        });
    }
    {
        let v = view.clone();
        view.messages.connect_row_activated(move |_, row| {
            if !v.row_opened(row) {
                return;
            }
            let m = v.message_rows.borrow().get(row.index() as usize).cloned();
            if let Some(m) = m {
                if v.in_drafts() {
                    v.clone().edit_draft(m.id);
                } else {
                    v.open_message(m, row);
                }
            }
        });
    }
    {
        let v = view.clone();
        view.sync_button.connect_clicked(move |_| v.clone().sync());
    }

    {
        let v = view.clone();
        compose_button.connect_clicked(move |_| v.clone().compose(Default::default()));
    }
    view.setup_reply();

    {
        let v = view.clone();
        archive_button.connect_clicked(move |_| v.clone().act(Action::Archive));
        let v = view.clone();
        delete_button.connect_clicked(move |_| v.clone().act(Action::Delete));
        let v = view.clone();
        view.unread_button.connect_clicked(move |_| v.clone().act(Action::ToggleSeen));
        let v = view.clone();
        view.star_button.connect_clicked(move |_| v.clone().act(Action::ToggleFlag));
        let v = view.clone();
        view.spam_button.connect_clicked(move |_| {
            let in_junk = v.current_in_junk();
            v.clone().act(Action::Spam(!in_junk));
        });
        let weak = Rc::downgrade(&view);
        crate::print::on_choose(&print_button, move |output| {
            if let Some(v) = weak.upgrade() {
                v.print(output);
            }
        });
        let weak = Rc::downgrade(&view);
        let toggle = search_toggle.clone();
        shortcuts::on(&toasts, move |command| {
            let Some(v) = weak.upgrade() else { return false };
            // With several selected, the actions are for them.
            let selected = v.selection.active();
            let open = selected || v.current_message.borrow().is_some();
            let action = match command {
                Command::New => return shortcuts::press(&compose_button),
                Command::Refresh => return shortcuts::press(&v.sync_button),
                Command::Search => {
                    toggle.set_active(true);
                    v.search.grab_focus();
                    return true;
                }
                Command::Reply => return shortcuts::press(&v.reply_buttons[0]),
                Command::ReplyAll => return shortcuts::press(&v.reply_buttons[1]),
                Command::Forward => return shortcuts::press(&v.reply_buttons[2]),
                Command::Print => return v.print(crate::print::Output::Printer),
                Command::SavePdf => return v.print(crate::print::Output::Pdf),
                Command::SaveAs if selected => return v.export_selected(),
                Command::SaveAs => {
                    return v.print(crate::print::Output::File(crate::print::Format::Eml));
                }
                Command::SelectMode => {
                    v.selection.toggle().set_active(!v.selection.toggle().is_active());
                    return true;
                }
                Command::Snooze => return v.open_snooze_menu(),
                Command::NextMessage => return v.step_message(1),
                Command::PreviousMessage => return v.step_message(-1),
                Command::MoveTo if open => return popup(v.selection.move_menu(), &v.move_menu),
                Command::LabelMenu if open => {
                    return popup(v.selection.label_menu(), &v.label_menu);
                }
                Command::Archive if selected => Some(Action::Archive),
                Command::Delete if selected => Some(Action::Delete),
                Command::ToggleRead if selected => Some(Action::ToggleSeen),
                Command::ToggleStar if selected => Some(Action::ToggleFlag),
                Command::Archive => return shortcuts::press(&archive_button),
                Command::Delete => return shortcuts::press(&delete_button),
                Command::ToggleRead => return shortcuts::press(&v.unread_button),
                Command::ToggleStar => return shortcuts::press(&v.star_button),
                Command::Spam => Some(Action::Spam(true)),
                Command::NotSpam => Some(Action::Spam(false)),
                Command::Label(n) => {
                    v.labels.borrow().get(n as usize - 1).map(|l| Action::ToggleLabel(l.id))
                }
                Command::ClearLabels => Some(Action::ClearLabels),
                _ => None,
            };
            match action {
                Some(a) if open => {
                    v.act(a);
                    true
                }
                _ => false,
            }
        });
        shortcuts::on_list(&view.messages, Scope::Mail);
    }
    {
        let v = view.clone();
        view.search.connect_search_changed(move |_| v.load_messages());
        let v = view.clone();
        save_search.connect_clicked(move |b| {
            // Searches look in Trash too, but nobody expects that of a folder.
            let c = SearchCriteria { include_trash: false, ..v.search_criteria() };
            crate::labels::folder_editor(b, &v.service, None, c, || {});
        });
        let weak = Rc::downgrade(&view);
        view.filters.connect_changed(move || {
            if let Some(v) = weak.upgrade() {
                v.load_messages();
            }
        });
        let weak = Rc::downgrade(&view);
        view.filter_bar.clear.connect_clicked(move |_| {
            if let Some(v) = weak.upgrade() {
                v.filters.clear();
                v.load_messages();
                v.search.grab_focus();
            }
        });
        // Closing the search removes its text; the filters go with it.
        let weak = Rc::downgrade(&view);
        search_bar.connect_search_mode_enabled_notify(move |bar| {
            let Some(v) = weak.upgrade() else { return };
            if !bar.is_search_mode() && v.filters.active() {
                v.filters.clear();
                v.load_messages();
            }
        });
    }
    // Preferences → Labels asks to reload when labels or virtual folders change.
    if let Some(app) = gtk::gio::Application::default() {
        let action = gtk::gio::SimpleAction::new(crate::labels::REFRESH_ACTION, None);
        let weak = Rc::downgrade(&view);
        action.connect_activate(move |_, _| {
            if let Some(v) = weak.upgrade() {
                v.load_folders();
            }
        });
        app.add_action(&action);
    }
    {
        let v = view.clone();
        view.search.connect_stop_search(move |e| {
            e.set_text("");
            v.load_messages();
        });
    }
    // Periodic automatic sync.
    {
        let weak = Rc::downgrade(&view);
        // Checked every minute, so a change in Preferences takes effect right away.
        let minutes = std::cell::Cell::new(0u32);
        glib::timeout_add_seconds_local(60, move || match weak.upgrade() {
            Some(v) => {
                minutes.set(minutes.get() + 1);
                let every = v.service.settings().mail.sync_minutes;
                if every > 0 && minutes.get() >= every && v.sync_button.is_sensitive() {
                    minutes.set(0);
                    v.sync();
                }
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
    }

    // Changes as they happen (IMAP IDLE); the periodic sync stays as a backup.
    {
        let (tx, mut rx) = tokio::sync::mpsc::channel::<MailChange>(16);
        // With it off in Preferences nothing is watched (the periodic sync remains).
        let ids: Vec<i64> = if view.service.settings().mail.idle {
            view.accounts.borrow().iter().map(|a| a.id).collect()
        } else {
            Vec::new()
        };
        for id in ids {
            let (svc, tx) = (view.service.clone(), tx.clone());
            let task = crate::RUNTIME.spawn(async move { svc.watch_mail(id, tx).await });
            view.idle_tasks.borrow_mut().push(task.abort_handle());
        }
        drop(tx);
        let weak = Rc::downgrade(&view);
        glib::spawn_future_local(async move {
            while let Some(change) = rx.recv().await {
                let Some(v) = weak.upgrade() else { break };
                v.sync_only(vec![change]);
            }
        });
    }

    view.apply_layout();
    VIEWS.with(|l| l.borrow_mut().push(Rc::downgrade(&view)));
    view.load_folders();
    view.clone().sync();
    toasts.upcast()
}

/// How much to distrust the links of a message: it depends on who sends it.
fn link_judge(service: &Arc<Service>, m: &MessageSummary) -> crate::link_address::Judge {
    let from = m.from.as_ref().map(|a| a.email.clone()).unwrap_or_default();
    let service = service.clone();
    Rc::new(move |link| service.link_risk(&from, link))
}

/// Opens the menu of the selected messages, if there are any, or else that of the open one.
fn popup(selected: &gtk::MenuButton, open: &gtk::MenuButton) -> bool {
    let button = if selected.is_mapped() { selected } else { open };
    if button.is_sensitive() {
        OverflowBar::popup(button);
    }
    button.is_sensitive()
}

/// Opens the folder with this role in the visible view.
pub fn go_to(role: FolderRole) -> bool {
    let views: Vec<_> = VIEWS.with(|l| l.borrow().iter().filter_map(|w| w.upgrade()).collect());
    views.iter().any(|v| v.toasts.is_mapped() && v.go_to(role))
}

thread_local! {
    /// Open views, to change their layout from Preferences.
    static VIEWS: RefCell<Vec<std::rc::Weak<MailView>>> = RefCell::default();
}

/// Applies the layout saved in the settings to the open mail views.
pub fn refresh_layout() {
    let views: Vec<_> = VIEWS.with(|l| {
        let mut l = l.borrow_mut();
        l.retain(|w| w.strong_count() > 0);
        l.iter().filter_map(std::rc::Weak::upgrade).collect()
    });
    for v in views {
        v.apply_layout();
    }
}

/// Adds a change to the pending ones, together with those of the same account.
fn add_change(queue: &mut Vec<MailChange>, c: MailChange) {
    let Some(q) = queue.iter_mut().find(|q| q.account_id == c.account_id) else {
        return queue.push(c);
    };
    q.folders = match (q.folders.take(), c.folders) {
        (Some(mut a), Some(b)) => {
            a.extend(b);
            a.sort();
            a.dedup();
            Some(a)
        }
        _ => None,
    };
}

/// Takes the pages out of the previous layout's containers.
fn detach(w: &gtk::Widget) {
    if let Some(paned) = w.downcast_ref::<gtk::Paned>() {
        for child in [paned.start_child(), paned.end_child()].into_iter().flatten() {
            detach(&child);
        }
        paned.set_start_child(None::<&gtk::Widget>);
        paned.set_end_child(None::<&gtk::Widget>);
    }
}

impl Drop for MailView {
    fn drop(&mut self) {
        for t in self.idle_tasks.take() {
            t.abort();
        }
    }
}

impl MailView {
    /// Places folders, list and reader according to the chosen layout.
    fn apply_layout(&self) {
        let layout = self.service.settings().view.layout;
        if self.layout.get() == Some(layout) {
            self.dividers.borrow().iter().for_each(|d| d.reload());
            return;
        }
        self.layout.set(Some(layout));
        if let Some(old) = self.toasts.child() {
            detach(&old);
            self.toasts.set_child(None::<&gtk::Widget>);
        }
        let (folders, list, reader) = (&self.folders_page, &self.list_page, &self.reader_page);
        // Window buttons: left ones in the top-left pane and right ones in the top-right pane.
        let [fh, lh, rh] = &self.headers;
        let right = if layout == Layout::Vertical { rh } else { lh };
        for h in [fh, lh, rh] {
            h.set_show_start_title_buttons(h == fh);
            h.set_show_end_title_buttons(h == right);
        }
        // The same colours as in the other views, which use a `NavigationSplitView`.
        let class = |w: &gtk::Widget, name, on| match on {
            true => w.add_css_class(name),
            false => w.remove_css_class(name),
        };
        // Below the list there are no window buttons, and the subject is already in the message.
        rh.set_visible(layout == Layout::Vertical);
        class(folders.upcast_ref(), "sidebar-pane", layout != Layout::Wide);
        class(list.upcast_ref(), "sidebar-pane", layout == Layout::Vertical);
        let divider = |size, start: &gtk::Widget, end: &gtk::Widget| {
            let d = Divider::new(&self.service, size, start, end);
            let paned = d.widget().clone();
            self.dividers.borrow_mut().push(d);
            paned
        };
        self.dividers.borrow_mut().clear();
        let (folders, list, reader) =
            (folders.upcast_ref(), list.upcast_ref(), reader.upcast_ref());
        let root = match layout {
            Layout::Vertical => {
                let right = divider(Size::ListWidth, list, reader);
                right.add_css_class("content-pane");
                divider(Size::FoldersWidth, folders, right.upcast_ref())
            }
            Layout::Classic => {
                let right = divider(Size::ListHeight, list, reader);
                right.add_css_class("content-pane");
                divider(Size::FoldersWidth, folders, right.upcast_ref())
            }
            Layout::Wide => {
                let top = divider(Size::FoldersWidth, folders, list);
                divider(Size::ListHeight, top.upcast_ref(), reader)
            }
        };
        self.toasts.set_child(Some(&root));
    }

    fn compose(self: Rc<Self>, draft: rustlook_core::OutgoingMessage) {
        let account = self.default_account();
        self.compose_with_id(draft, None, account);
    }

    /// Desktop notifications of the new mail: the urgent messages and, unless the window is in
    /// front, the others.
    fn notify_new_mail(&self, mut notices: Vec<MailNotice>) {
        notices.sort_by_key(|n| std::cmp::Reverse(n.date));
        let (urgent, normal): (Vec<_>, Vec<_>) = notices.into_iter().partition(|n| n.urgent);
        let show = |id: &str, list: &[MailNotice], priority| {
            let Some(latest) = list.first() else { return };
            let from = latest.from.as_ref().map(|a| a.name.as_ref().unwrap_or(&a.email).as_str());
            let body = format!("{}: {}", from.unwrap_or_default(), latest.subject);
            notifications::show(id, &new_messages_text(list.len()), Some(&body), priority);
        };
        if !notifications::held_back(&self.service, &self.toasts) {
            show("new-mail", &normal, NotificationPriority::Normal);
        }
        show("new-mail-urgent", &urgent, NotificationPriority::Urgent);
    }

    /// Account of a folder (to reply or move from the right account).
    fn account_of_folder(&self, folder_id: i64) -> i64 {
        let folder = self.service.store().folder(folder_id);
        folder.map(|f| f.account_id).unwrap_or_else(|_| self.default_account())
    }

    /// Account of the open folder, or the first one.
    fn default_account(&self) -> i64 {
        if let Some(Entry::Folder(id)) = self.current.get() {
            let folder = self.service.store().folder(id);
            if let Ok(f) = folder {
                return f.account_id;
            }
        }
        self.accounts.borrow().first().map(|a| a.id).unwrap_or_default()
    }

    fn compose_with_id(
        self: Rc<Self>,
        draft: rustlook_core::OutgoingMessage,
        id: Option<String>,
        account_id: i64,
    ) {
        let v = self.clone();
        crate::compose::present(&self.toasts, &self.service, account_id, draft, id, move |toast| {
            v.toasts.add_toast(toast);
            v.clone().sync();
        });
    }

    /// Is the open folder the drafts one?
    fn in_drafts(&self) -> bool {
        let Some(Entry::Folder(id)) = self.current.get() else { return false };
        let folder = self.service.store().folder(id);
        folder.map(|f| f.role == Some(FolderRole::Drafts)).unwrap_or(false)
    }

    /// Opens a saved draft in the composer to continue with it.
    fn edit_draft(self: Rc<Self>, message_id: i64) {
        let opened = self.service.open_draft(message_id);
        match opened {
            Ok((draft, id)) => {
                let folder = self.service.store().message(message_id).map(|m| m.folder_id);
                let account = folder.map(|f| self.account_of_folder(f));
                let account = account.unwrap_or_else(|_| self.default_account());
                self.compose_with_id(draft, id, account)
            }
            Err(e) => self
                .toasts
                .add_toast(adw::Toast::new(&trf!("Could not open the draft: {e}", e = e))),
        }
    }

    /// Shows the spinner until the matching [`work_ended`](Self::work_ended).
    fn work_started(&self) {
        self.tasks.set(self.tasks.get() + 1);
        self.spinner.set_visible(true);
    }

    fn work_ended(&self) {
        self.tasks.set(self.tasks.get().saturating_sub(1));
        self.spinner.set_visible(self.tasks.get() > 0);
    }

    /// Syncs every folder of every account.
    fn sync(self: Rc<Self>) {
        let all = |a: &rustlook_core::Account| MailChange { account_id: a.id, folders: None };
        let all = self.accounts.borrow().iter().map(all).collect();
        self.sync_only(all);
    }

    /// Syncs what has changed. If a sync is in progress, when it ends.
    fn sync_only(self: Rc<Self>, changes: Vec<MailChange>) {
        if !self.sync_button.is_sensitive() {
            let mut queue = self.sync_queue.borrow_mut();
            for c in changes {
                add_change(&mut queue, c);
            }
            return;
        }
        self.sync_button.set_sensitive(false);
        self.work_started();
        let accounts: Vec<(MailChange, String)> = {
            let known = self.accounts.borrow();
            let email = |id| known.iter().find(|a| a.id == id).map(|a| a.email.clone());
            changes.into_iter().filter_map(|c| email(c.account_id).map(|e| (c, e))).collect()
        };
        // The list of folders itself may have changed.
        let whole = accounts.iter().any(|(c, _)| c.folders.is_none());
        let svc = self.service.clone();
        glib::spawn_future_local(async move {
            // One failing account does not prevent syncing the others.
            let res = run_bg(async move {
                let (mut new_messages, mut archived) = (0, 0);
                let (mut notices, mut errors) = (Vec::new(), Vec::new());
                let mut changed = whole;
                for (c, email) in accounts {
                    match svc.sync_folders(c.account_id, c.folders.as_deref()).await {
                        Ok(r) => {
                            changed |= r.changed();
                            new_messages += r.new_messages;
                            archived += r.archived;
                            notices.extend(r.notices);
                        }
                        Err(e) => {
                            // Something may have been downloaded before the error.
                            changed = true;
                            errors.push(format!("{email}: {e}"));
                        }
                    }
                }
                (new_messages, archived, changed, notices, errors)
            })
            .await;
            self.sync_button.set_sensitive(true);
            self.work_ended();
            let (new_messages, archived, changed, notices, errors) = res;
            if changed {
                self.load_folders();
            }
            if archived > 0 {
                self.load_messages();
                self.toasts.add_toast(adw::Toast::new(&match archived {
                    1 => tr("1 old message archived").to_string(),
                    n => trf!("{n} old messages archived", n = n),
                }));
            }
            if new_messages > 0 {
                self.toasts.add_toast(adw::Toast::new(&new_messages_text(new_messages)));
            }
            self.notify_new_mail(notices);
            for e in errors {
                self.toasts.add_toast(
                    adw::Toast::builder()
                        .title(trf!("Error syncing {e}", e = e))
                        .timeout(8)
                        .build(),
                );
            }
            let queue = self.sync_queue.take();
            if !queue.is_empty() {
                self.sync_only(queue);
            }
        });
    }

    fn load_folders(&self) {
        let accounts = self.service.store().accounts().unwrap_or_default();
        let multi = accounts.len() > 1;
        self.folders.remove_all();
        let mut entries = Vec::new();
        let any_snoozed = self.service.store().snoozed_count().unwrap_or(0) > 0;
        if multi {
            self.folders.append(&unified_row(&self.service));
            entries.push(Some(Entry::Unified));
            if any_snoozed {
                self.folders.append(&snoozed_row(&self.service));
                entries.push(Some(Entry::Snoozed));
            }
        }
        for a in &accounts {
            if multi {
                self.folders.append(&section_header(&a.email));
                entries.push(None);
            }
            for f in self.service.store().folders(a.id).unwrap_or_default() {
                self.folders.append(&folder_row(&f));
                entries.push(Some(Entry::Folder(f.id)));
            }
        }
        if any_snoozed && !multi {
            self.folders.append(&snoozed_row(&self.service));
            entries.push(Some(Entry::Snoozed));
        }
        let labels = self.service.store().labels().unwrap_or_default();
        if !labels.is_empty() {
            self.folders.append(&section_header(tr("Labels")));
            entries.push(None);
            for l in &labels {
                self.folders.append(&gtk::ListBoxRow::builder().child(&label_content(l)).build());
                entries.push(Some(Entry::Label(l.id)));
            }
        }
        self.filters.set_choices(&accounts, &labels);
        *self.labels.borrow_mut() = labels;
        let settings = self.service.settings().labels;
        let virtual_folders = self.service.store().saved_searches().unwrap_or_default();
        if settings.show_virtual_folders && !virtual_folders.is_empty() {
            self.folders.append(&section_header(tr("Virtual folders")));
            entries.push(None);
            for f in &virtual_folders {
                let content = virtual_content(&self.service, f, settings.virtual_unread_counts);
                self.folders.append(&gtk::ListBoxRow::builder().child(&content).build());
                entries.push(Some(Entry::Virtual(f.id)));
            }
        }
        *self.accounts.borrow_mut() = accounts;
        let selected = self
            .current
            .get()
            .filter(|c| entries.contains(&Some(*c)))
            .or_else(|| entries.iter().flatten().next().copied());
        let pos = selected.and_then(|s| entries.iter().position(|e| *e == Some(s)));
        *self.entries.borrow_mut() = entries;
        match pos {
            Some(pos) => {
                self.current.set(selected);
                self.folders.select_row(self.folders.row_at_index(pos as i32).as_ref());
                // select_row does not emit the signal if it was already selected.
                self.load_messages();
            }
            None => self.load_messages(),
        }
    }

    /// What is being searched for: the text and the filters.
    fn search_criteria(&self) -> SearchCriteria {
        SearchCriteria { query: self.search.text().trim().into(), ..self.filters.criteria() }
    }

    fn load_messages(&self) {
        let filtered = self.filters.active();
        let criteria = self.search_criteria();
        let searching = filtered || !criteria.query.is_empty();
        self.filter_bar.show(filtered.then(|| self.filters.describe()));
        // Those that are leaving are taken out below: others come in their place.
        let page = i64::from(self.service.settings().mail.page_size) + self.leaving.len() as i64;
        let store = self.service.store();
        let mut error = None;
        let (mut list, empty) = if searching {
            self.list_page.set_title(tr("Results"));
            let r = store.search_with(&criteria, page).unwrap_or_else(|e| {
                error = Some(e.to_string());
                Vec::new()
            });
            (r, tr("No results"))
        } else if let Some(Entry::Unified) = self.current.get() {
            self.list_page.set_title(tr(UNIFIED_TITLE));
            (
                store.messages_by_role(FolderRole::Inbox, page, 0).unwrap_or_default(),
                tr("No messages"),
            )
        } else if let Some(Entry::Folder(folder_id)) = self.current.get() {
            if let Ok(f) = store.folder(folder_id) {
                self.list_page.set_title(&display_name(&f));
            }
            (store.messages(folder_id, page, 0).unwrap_or_default(), tr("Empty folder"))
        } else if let Some(Entry::Label(id)) = self.current.get() {
            if let Ok(l) = store.label(id) {
                self.list_page.set_title(&l.name);
            }
            (
                store.messages_with_label(id, page).unwrap_or_default(),
                tr("No messages with this label"),
            )
        } else if let Some(Entry::Snoozed) = self.current.get() {
            self.list_page.set_title(tr("Snoozed"));
            (store.snoozed_messages().unwrap_or_default(), tr("No messages"))
        } else if let Some(Entry::Virtual(id)) = self.current.get() {
            match store.saved_search(id) {
                Ok(f) => {
                    self.list_page.set_title(&f.name);
                    (store.find_messages(&f.criteria, page).unwrap_or_default(), tr("No messages"))
                }
                Err(_) => (Vec::new(), tr("No messages")),
            }
        } else {
            (Vec::new(), tr("Empty folder"))
        };
        drop(store);
        list.retain(|m| !self.leaving.is_leaving(m));
        let kept = self.keep_selection(searching.then_some(criteria));
        let focused = self.take_focus();
        self.messages.remove_all();
        let labels = self.labels.borrow();
        let shown: &[Label] =
            if self.service.settings().labels.show_in_list { &labels } else { &[] };
        // Searches, drafts and snoozed messages are not grouped into conversations.
        let snoozed = self.current.get() == Some(Entry::Snoozed);
        let threads = if !searching && !self.in_drafts() && !snoozed {
            crate::thread_view::group(&self.service, list)
        } else {
            crate::thread_view::group_none(list)
        };
        let mut expanders = Vec::new();
        let mut avatars = Vec::new();
        let with_avatars = self.service.settings().view.avatars;
        for t in &threads {
            let m = crate::thread_view::row_summary(t);
            let avatar = with_avatars.then(|| crate::avatars::sender(&m));
            let row = message_row(&m, shown, avatar.as_ref());
            avatars.extend(avatar.map(|a| (m.id, a)));
            crate::thread_view::add_badge(&row, t);
            if let Some(b) = crate::thread_view::add_expander(&self.service, &row, t) {
                let (weak, r) = (self.this.borrow().clone(), row.clone());
                b.connect_toggled(move |b| {
                    if let Some(v) = weak.upgrade() {
                        v.toggle_thread(&r, b.is_active());
                    }
                });
                expanders.push((b, crate::thread_view::key(t)));
            }
            self.selection.add_check(&row);
            self.messages.append(&row);
        }
        crate::avatars::show_senders(&self.service, avatars);
        let list = threads.iter().map(crate::thread_view::to_open).collect();
        *self.thread_rows.borrow_mut() = threads;
        drop(labels);
        let empty = adw::StatusPage::builder().title(empty).icon_name("folder-symbolic").build();
        // E.g. a range of dates the wrong way round.
        empty.set_description(error.as_deref());
        self.messages.set_placeholder(Some(&empty));
        *self.message_rows.borrow_mut() = list;
        self.expansion.borrow_mut().set_default(self.service.settings().threads.expanded);
        for (b, key) in expanders {
            let open = self.expansion.borrow().is_open(&key);
            if open {
                b.set_active(true);
            }
        }
        if self.message_rows.borrow().is_empty() && !self.stays_open_without_rows() {
            self.clear_reader();
        }
        self.restore_selection(kept);
        if let Some(at) = focused {
            self.focus_row(at);
        }
    }

    /// With the list empty, does the open message stay in the reader? Only if it was opened from
    /// this same search, virtual folder or label and has just stopped matching: reading the last
    /// one of an "Unread" folder must not close it.
    fn stays_open_without_rows(&self) -> bool {
        let listed = self.listed();
        let by_criteria = matches!(
            listed,
            Some((_, Some(_)) | (Some(Entry::Label(_) | Entry::Virtual(_)), None))
        );
        if !by_criteria || *self.opened_from.borrow() != listed {
            return false;
        }
        let open = self.current_message.borrow().as_ref().map(|(m, _)| m.id);
        open.is_some_and(|id| self.service.store().message(id).is_ok())
    }

    /// On reload (e.g. after a sync) the open message stays selected.
    fn select_open_message(&self) {
        let open = self.current_message.borrow().as_ref().map(|(m, _)| m.id);
        let pos = open.and_then(|id| {
            let rows = self.message_rows.borrow();
            // From the bottom up: in an expanded thread, the message's own row.
            rows.iter().rposition(|m| m.id == id)
        });
        self.messages.unselect_all();
        if let Some(row) = pos.and_then(|i| self.messages.row_at_index(i as i32)) {
            self.messages.select_row(Some(&row));
        }
    }

    /// Nested view: inserts (or removes) under the thread's row one row per message, as a tree.
    /// The new rows open their message like any other.
    fn toggle_thread(&self, row: &gtk::ListBoxRow, open: bool) {
        let idx = row.index();
        if idx < 0 {
            return;
        }
        let Some(t) = self.thread_rows.borrow().get(idx as usize).cloned() else { return };
        let at = idx as usize + 1;
        self.expansion.borrow_mut().set_open(crate::thread_view::key(&t), open);
        if open {
            let mut tree = crate::thread_view::full_thread(&self.service, &t);
            tree.retain(|(_, m, _)| !self.leaving.is_leaving(m));
            let mut rows = self.message_rows.borrow_mut();
            let mut threads = self.thread_rows.borrow_mut();
            for (k, (depth, m, folder)) in tree.into_iter().enumerate() {
                let child = crate::thread_view::child_row(depth, &m, folder.as_deref());
                self.selection.add_check(&child);
                self.messages.insert(&child, (at + k) as i32);
                rows.insert(at + k, m);
                threads.insert(at + k, t.clone());
            }
        } else {
            // The expanded rows following the thread's row are removed.
            self.change_selection(|| {
                loop {
                    let Some(child) = self.messages.row_at_index(at as i32) else { break };
                    if !child.has_css_class("thread-child") {
                        break;
                    }
                    self.messages.remove(&child);
                    self.message_rows.borrow_mut().remove(at);
                    self.thread_rows.borrow_mut().remove(at);
                }
            });
        }
    }

    fn open_message(self: &Rc<Self>, m: MessageSummary, row: &gtk::ListBoxRow) {
        self.reader_page.set_title(&m.subject);
        while let Some(child) = self.reader.first_child() {
            self.reader.remove(&child);
        }
        self.reader.set_margin_top(18);
        self.reader.set_margin_bottom(18);
        self.reader.set_margin_start(18);
        self.reader.set_margin_end(18);

        let subject = gtk::Label::builder()
            .label(if m.subject.is_empty() { tr("(no subject)") } else { &m.subject })
            .wrap(true)
            .xalign(0.0)
            .selectable(true)
            .css_classes(["title-2"])
            .build();
        let from = m
            .from
            .as_ref()
            .map(|a| match &a.name {
                Some(n) => format!("{n} <{}>", a.email),
                None => a.email.clone(),
            })
            .unwrap_or_default();
        let to = m.to.iter().map(|a| a.email.as_str()).collect::<Vec<_>>().join(", ");
        let meta = gtk::Label::builder()
            .label(trf!(
                "From: {from}\nTo: {to}\nDate: {}",
                from = from,
                to = to,
                m.date.with_timezone(&chrono::Local).format("%d/%m/%Y %H:%M")
            ))
            .xalign(0.0)
            .wrap(true)
            .selectable(true)
            .css_classes(["dim-label"])
            .build();
        let body = self.service.store().message_body(m.id).ok().flatten();
        let atts = self.service.store().attachments(m.id).unwrap_or_default();
        let reading = self.service.settings().reading;
        let (text, html) = match body {
            // Without a preference for HTML the text is shown, unless there is none.
            Some(b) => {
                let text = b.text.unwrap_or_default();
                let html = b.html.filter(|_| reading.prefer_html || text.trim().is_empty());
                (text, html)
            }
            None => (tr("(the body has not been downloaded yet)").into(), None),
        };
        *self.current_message.borrow_mut() = Some((m.clone(), text.clone()));
        *self.opened_from.borrow_mut() = self.listed();
        self.set_reply_sensitive(true);
        self.update_reader_actions();
        // Opening it marks it as read (if so configured).
        let mark = reading.mark_read_on_open;
        self.update_action_icons(&rustlook_core::Flags { seen: m.flags.seen || mark, ..m.flags });
        self.move_menu.set_popover(Some(
            &self.move_popover(self.account_of_folder(m.folder_id), Some(m.folder_id)),
        ));
        self.label_menu.set_popover(Some(&self.label_popover(&m.labels)));
        let translation = crate::translation_bar::Translation::new(
            &self.service,
            m.id,
            &subject,
            &self.toasts,
            crate::translation_bar::Body {
                html: html.map(|h| crate::attachments::inline_images(&h, &self.service, &atts)),
                text: text.clone(),
            },
            link_judge(&self.service, &m),
        );
        self.reader.append(&subject);
        self.reader.append(&crate::avatars::header(&self.service, &m, &meta));
        self.show_reader_labels(&m.labels);
        self.reader.append(&self.reader_labels);
        self.reader.append(&crate::unsubscribe_bar::bar(&self.service, m.id, &self.toasts));
        self.reader.append(&crate::receipts::slot(&self.service, m.id, &self.toasts));
        let listed = self
            .thread_rows
            .borrow()
            .get(row.index() as usize)
            .map(|t| t.messages.clone())
            .unwrap_or_default();
        let on_open: Rc<dyn Fn(MessageSummary)> = {
            let (v, row) = (self.clone(), row.clone());
            Rc::new(move |other| {
                // Opened afterwards: the calling strip is destroyed when another message opens.
                let (v, row) = (v.clone(), row.clone());
                glib::idle_add_local_once(move || v.open_message(other, &row));
            })
        };
        if let Some(strip) = crate::thread_view::strip(&self.service, &m, &listed, on_open) {
            self.reader.append(&strip);
        }
        self.reader.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        let notice = crate::phishing_view::Notice::new(&self.service, m.id);
        self.reader.append(&notice.area);
        notice.check(None);
        self.reader.append(&translation.bar);
        self.reader.append(&crate::invitation_view::slot(&self.service, m.id));
        // What follows is replaced if the message is signed or encrypted.
        let slot = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .vexpand(true)
            .build();
        if let Some(bar) = crate::attachments::bar(&self.service, &atts) {
            slot.append(&bar);
        }
        slot.append(&translation.area);
        self.reader.append(&slot);
        self.open_protected(m.id, &slot, notice, translation, reading.prefer_html);

        if !m.flags.seen && mark {
            // In a thread, the row stays bold while anything is unread. Each expanded row keeps its
            // own copy of the thread: all of them are updated.
            let thread_unread = {
                let mut threads = self.thread_rows.borrow_mut();
                for t in threads.iter_mut() {
                    crate::thread_view::mark_seen(Some(t), m.id);
                }
                threads.get(row.index() as usize).map(|t| t.unread).unwrap_or(0)
            };
            // The thread's row: the same one or, in the nested view, the one above.
            let mut thread_row = Some(row.clone());
            if row.has_css_class("thread-child") {
                crate::thread_view::mark_child_read(row);
                let mut i = row.index();
                thread_row = None;
                while i > 0 {
                    i -= 1;
                    match self.messages.row_at_index(i) {
                        Some(r) if r.has_css_class("thread-child") => continue,
                        r => {
                            thread_row = r;
                            break;
                        }
                    }
                }
            }
            if let Some(row) = thread_row.filter(|_| thread_unread == 0) {
                row.remove_css_class("unread");
                if let Some(text) = crate::thread_view::row_text(&row) {
                    text.remove_css_class("unread");
                    set_bold(&text, false);
                }
            }
            let flags = rustlook_core::Flags { seen: true, ..m.flags };
            let (svc, id) = (self.service.clone(), m.id);
            let v = self.clone();
            glib::spawn_future_local(async move {
                let res = run_bg(async move {
                    svc.set_message_flags(id, flags).await.map_err(|e| e.to_string())
                })
                .await;
                if let Err(e) = res {
                    tracing::warn!(error = %e, "could not mark as read on the server");
                }
                v.refresh_folder_counts();
            });
        }
    }

    /// If the message is signed or encrypted, opens it in the background and puts the status and
    /// the decrypted content in `slot`.
    fn open_protected(
        self: &Rc<Self>,
        id: i64,
        slot: &gtk::Box,
        notice: crate::phishing_view::Notice,
        translation: crate::translation_bar::Translation,
        prefer_html: bool,
    ) {
        let (svc, v, slot) = (self.service.clone(), self.clone(), slot.clone());
        glib::spawn_future_local(async move {
            let s2 = svc.clone();
            let r =
                run_bg(async move { s2.open_protected(id).await.map_err(|e| e.to_string()) }).await;
            // Is the same message still open?
            let open = v.current_message.borrow().as_ref().map(|(m, _)| m.clone());
            if open.is_none_or(|m| m.id != id) {
                return;
            }
            let opened = match r {
                Ok(Some(o)) => o,
                Ok(None) => return,
                Err(e) => {
                    tracing::warn!(error = %e, "could not open the protected message");
                    return;
                }
            };
            let banner = crate::secure_view::banner(&opened.protection);
            if opened.protection.error.is_some() {
                slot.prepend(&banner);
                return;
            }
            notice.check(Some((opened.text.clone(), opened.html.clone())));
            while let Some(c) = slot.first_child() {
                slot.remove(&c);
            }
            slot.append(&banner);
            if let Some(bar) = crate::attachments::bar_data(&opened.attachments) {
                slot.append(&bar);
            }
            let text = opened.text.clone().unwrap_or_default();
            let html = opened.html.filter(|_| prefer_html || text.trim().is_empty());
            let html =
                html.map(|h| crate::attachments::inline_images_data(&h, &opened.attachments));
            let body = crate::translation_bar::Body { text: text.clone(), html };
            translation.replace_original(body, opened.protection.encrypted);
            slot.append(&translation.area);
            // Reply quotes the decrypted text.
            if let Some((_, t)) = v.current_message.borrow_mut().as_mut() {
                *t = text;
            }
        });
    }

    /// Prints the open message or saves it. Returns whether there is one.
    fn print(&self, output: crate::print::Output) -> bool {
        let id = self.current_message.borrow().as_ref().map(|(m, _)| m.id);
        if let Some(id) = id {
            crate::print::message(&self.toasts, &self.service, id, output);
        }
        id.is_some()
    }

    /// Is the open message in Junk?
    fn current_in_junk(&self) -> bool {
        let Some(folder) = self.current_message.borrow().as_ref().map(|(m, _)| m.folder_id) else {
            return false;
        };
        let role = self.service.store().folder(folder).ok().and_then(|f| f.role);
        role == Some(rustlook_core::FolderRole::Junk)
    }

    fn update_action_icons(&self, f: &rustlook_core::Flags) {
        let junk = self.current_in_junk();
        self.spam_button.set_icon_name(if junk {
            "mail-mark-notjunk-symbolic"
        } else {
            "mail-mark-junk-symbolic"
        });
        if junk {
            shortcuts::tooltip(&self.spam_button, tr("Not spam"), Command::NotSpam);
        } else {
            shortcuts::tooltip(&self.spam_button, tr("Spam"), Command::Spam);
        }
        let seen = f.seen;
        self.unread_button.set_icon_name(if seen {
            "mail-unread-symbolic"
        } else {
            "mail-read-symbolic"
        });
        let text = if seen { tr("Mark as unread") } else { tr("Mark as read") };
        shortcuts::tooltip(&self.unread_button, text, Command::ToggleRead);
        self.star_button.set_icon_name(if f.flagged {
            "starred-symbolic"
        } else {
            "non-starred-symbolic"
        });
        let text = if f.flagged { tr("Unstar") } else { tr("Star") };
        shortcuts::tooltip(&self.star_button, text, Command::ToggleStar);
    }

    fn move_popover(self: &Rc<Self>, account: i64, except: Option<i64>) -> gtk::Popover {
        let list = gtk::ListBox::builder().css_classes(["navigation-sidebar"]).build();
        let folders: Vec<_> = self
            .service
            .store()
            .folders(account)
            .unwrap_or_default()
            .into_iter()
            .filter(|f| Some(f.id) != except)
            .collect();
        for f in &folders {
            list.append(&crate::icons::content(folder_icon(f), &display_name(f)));
        }
        let popover = gtk::Popover::builder().child(&list).build();
        let v = self.clone();
        let p = popover.clone();
        list.connect_row_activated(move |_, row| {
            if let Some(f) = folders.get(row.index() as usize) {
                p.popdown();
                v.clone().act(Action::Move(f.id));
            }
        });
        popover
    }

    /// The buttons of the reader are for the open message; with several selected they are off,
    /// so that it is clear which ones the action is for.
    fn update_reader_actions(&self) {
        let open = self.current_message.borrow().is_some();
        self.actions.set_sensitive(open && !self.selection.active());
    }

    /// Runs an action on the open message (or on the selected ones, if there are several), in
    /// the background.
    fn act(self: Rc<Self>, action: Action) {
        if self.selection.active() {
            self.act_selected(action);
            return;
        }
        let Some((m, _)) = self.current_message.borrow().clone() else { return };
        let id = m.id;
        let takes_away = match action {
            Action::Archive => Some(BulkAction::Archive),
            Action::Delete => Some(BulkAction::Delete),
            Action::Move(folder_id) => Some(BulkAction::Move { folder_id }),
            Action::Spam(true) => Some(BulkAction::Spam),
            Action::Spam(false) => Some(BulkAction::NotSpam),
            Action::ToggleSeen
            | Action::ToggleFlag
            | Action::ToggleLabel(_)
            | Action::ClearLabels => None,
        };
        if let Some(action) = takes_away {
            return self.take_away(&[id], action);
        }
        // Current state: after opening it, the message is read.
        let current = self.service.store().message(id).map(|x| x.flags).unwrap_or(m.flags);
        let svc = self.service.clone();
        self.actions.set_sensitive(false);
        self.work_started();
        glib::spawn_future_local(async move {
            let res = run_bg(async move {
                let flags = match action {
                    Action::ToggleSeen => rustlook_core::Flags { seen: !current.seen, ..current },
                    Action::ToggleFlag => {
                        rustlook_core::Flags { flagged: !current.flagged, ..current }
                    }
                    Action::ToggleLabel(l) => {
                        return svc.toggle_message_label(id, l).await.map(|_| ());
                    }
                    Action::ClearLabels => return svc.set_message_labels(id, &[]).await,
                    // Done above.
                    Action::Archive | Action::Delete | Action::Move(_) | Action::Spam(_) => {
                        return Ok(());
                    }
                };
                svc.set_message_flags(id, flags).await
            })
            .await;
            self.work_ended();
            self.update_reader_actions();
            match res {
                Err(e) => self
                    .toasts
                    .add_toast(adw::Toast::builder().title(e.to_string()).timeout(6).build()),
                Ok(()) => {
                    self.refresh_open_message(id);
                    self.load_messages();
                    self.refresh_folder_counts();
                }
            }
        });
    }

    /// Shows the current flags and labels of the open message.
    fn refresh_open_message(self: &Rc<Self>, id: i64) {
        // Another one may have been opened since the action started.
        if self.current_message.borrow().as_ref().is_none_or(|(m, _)| m.id != id) {
            return;
        }
        // Careful: do not chain another store() inside the if-let (the temporary guard lives for
        // the whole block and would deadlock the mutex).
        let updated = self.service.store().message(id);
        let Ok(updated) = updated else { return };
        self.update_action_icons(&updated.flags);
        self.show_reader_labels(&updated.labels);
        self.label_menu.set_popover(Some(&self.label_popover(&updated.labels)));
        if let Some((m, _)) = self.current_message.borrow_mut().as_mut() {
            *m = updated;
        }
    }

    /// Labels of the open message under the header.
    fn show_reader_labels(&self, ids: &[i64]) {
        while let Some(c) = self.reader_labels.first_child() {
            self.reader_labels.remove(&c);
        }
        let chips = crate::labels::chips(&self.labels.borrow(), ids, false);
        self.reader_labels.set_visible(chips.is_some());
        if let Some(c) = chips {
            self.reader_labels.append(&c);
        }
    }

    /// Label menu of the open message: one checkbox per label.
    fn label_popover(self: &Rc<Self>, current: &[i64]) -> gtk::Popover {
        let list = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let popover = gtk::Popover::builder().child(&list).build();
        for (i, l) in self.labels.borrow().iter().enumerate() {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            row.append(&crate::labels::dot(&l.color));
            row.append(&gtk::Label::builder().label(&l.name).xalign(0.0).hexpand(true).build());
            if i < 9 {
                row.append(
                    &gtk::Label::builder()
                        .label((i + 1).to_string())
                        .css_classes(["dim-label", "caption"])
                        .build(),
                );
            }
            let check =
                gtk::CheckButton::builder().child(&row).active(current.contains(&l.id)).build();
            let (v, id, p) = (self.clone(), l.id, popover.clone());
            check.connect_toggled(move |_| {
                p.popdown();
                v.clone().act(Action::ToggleLabel(id));
            });
            list.append(&check);
        }
        list.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        let manage = gtk::Button::builder()
            .child(&crate::icons::content("preferences-system-symbolic", tr("Manage labels…")))
            .css_classes(["flat"])
            .action_name("app.preferences")
            .build();
        list.append(&manage);
        popover
    }

    fn clear_reader(&self) {
        while let Some(child) = self.reader.first_child() {
            self.reader.remove(&child);
        }
        self.reader_page.set_title(tr("Message"));
        *self.current_message.borrow_mut() = None;
        self.set_reply_sensitive(false);
        self.actions.set_sensitive(false);
        self.update_action_icons(&rustlook_core::Flags { seen: true, ..Default::default() });
    }

    /// Updates the unread counters without losing the selection.
    fn refresh_folder_counts(&self) {
        for (i, e) in self.entries.borrow().iter().enumerate() {
            let Some(row) = self.folders.row_at_index(i as i32) else { continue };
            match e {
                Some(Entry::Unified) => row.set_child(Some(&unified_content(&self.service))),
                Some(Entry::Snoozed) => row.set_child(Some(&snoozed_content(&self.service))),
                Some(Entry::Folder(id)) => {
                    let folder = self.service.store().folder(*id);
                    if let Ok(f) = folder {
                        row.set_child(Some(&folder_content(&f)));
                    }
                }
                Some(Entry::Virtual(id)) => {
                    let counts = self.service.settings().labels.virtual_unread_counts;
                    let f = self.service.store().saved_search(*id);
                    if let Ok(f) = f {
                        row.set_child(Some(&virtual_content(&self.service, &f, counts)));
                    }
                }
                Some(Entry::Label(_)) | None => {}
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Action {
    Archive,
    /// `true`: it is spam; `false`: it is not.
    Spam(bool),
    Delete,
    Move(i64),
    ToggleSeen,
    ToggleFlag,
    ToggleLabel(i64),
    ClearLabels,
}

const UNIFIED_TITLE: &str = msg!("All inboxes");

fn unified_row(service: &Service) -> gtk::ListBoxRow {
    gtk::ListBoxRow::builder().child(&unified_content(service)).build()
}

fn unified_content(service: &Service) -> gtk::Box {
    let unread = service.store().unread_by_role(FolderRole::Inbox).unwrap_or(0);
    sidebar_content("mail-send-receive-symbolic", tr(UNIFIED_TITLE), unread)
}

fn snoozed_row(service: &Service) -> gtk::ListBoxRow {
    gtk::ListBoxRow::builder().child(&snoozed_content(service)).build()
}

/// With how many there are, read or not.
fn snoozed_content(service: &Service) -> gtk::Box {
    let count = service.store().snoozed_count().unwrap_or(0);
    sidebar_content(crate::snooze::ICON, tr("Snoozed"), count)
}

/// Non-selectable header (account email, "Labels"…).
fn new_messages_text(n: usize) -> String {
    match n {
        1 => tr("1 new message").to_string(),
        n => trf!("{n} new messages", n = n),
    }
}

fn section_header(text: &str) -> gtk::ListBoxRow {
    let label = gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .margin_top(12)
        .css_classes(["heading", "dim-label"])
        .build();
    gtk::ListBoxRow::builder().child(&label).selectable(false).activatable(false).build()
}

fn folder_row(f: &Folder) -> gtk::ListBoxRow {
    gtk::ListBoxRow::builder().child(&folder_content(f)).build()
}

fn folder_icon(f: &Folder) -> &'static str {
    match f.role {
        Some(FolderRole::Inbox) => "mail-unread-symbolic",
        Some(FolderRole::Sent) => "mail-send-symbolic",
        Some(FolderRole::Drafts) => "document-edit-symbolic",
        Some(FolderRole::Trash) => "user-trash-symbolic",
        Some(FolderRole::Junk) => "mail-mark-junk-symbolic",
        Some(FolderRole::Archive) => "folder-download-symbolic",
        None => "folder-symbolic",
    }
}

fn folder_content(f: &Folder) -> gtk::Box {
    sidebar_content(folder_icon(f), &display_name(f), f.unread_count)
}

fn label_content(l: &Label) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    b.append(&crate::labels::dot(&l.color));
    b.append(
        &gtk::Label::builder()
            .label(&l.name)
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build(),
    );
    b
}

fn virtual_content(service: &Service, f: &rustlook_core::SavedSearch, counts: bool) -> gtk::Box {
    let unread = if counts { service.store().count_unread(&f.criteria).unwrap_or(0) } else { 0 };
    sidebar_content("folder-saved-search-symbolic", &f.name, unread)
}

fn sidebar_content(icon: &str, name: &str, unread: i64) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    b.append(&gtk::Image::from_icon_name(icon));
    b.append(
        &gtk::Label::builder()
            .label(name)
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build(),
    );
    if unread > 0 {
        b.append(
            &gtk::Label::builder()
                .label(unread.to_string())
                .css_classes(["dim-label", "numeric"])
                .build(),
        );
    }
    b
}

/// Translated name for special folders; the server's for the rest.
pub(crate) fn display_name(f: &Folder) -> String {
    match f.role {
        Some(FolderRole::Inbox) => tr("Inbox").into(),
        Some(FolderRole::Sent) => tr("Sent").into(),
        Some(FolderRole::Drafts) => tr("Drafts").into(),
        Some(FolderRole::Trash) => tr("Trash").into(),
        Some(FolderRole::Junk) => tr("Junk").into(),
        Some(FolderRole::Archive) => tr("Archive").into(),
        _ => f.name.clone(),
    }
}

fn message_row(
    m: &MessageSummary,
    labels: &[Label],
    avatar: Option<&adw::Avatar>,
) -> gtk::ListBoxRow {
    let sender = m
        .from
        .as_ref()
        .map(|a| a.name.clone().unwrap_or_else(|| a.email.clone()))
        .unwrap_or_else(|| tr("(no sender)").into());
    let date = m.date.with_timezone(&chrono::Local);
    let today = chrono::Local::now().date_naive();
    let date = if date.date_naive() == today {
        date.format("%H:%M").to_string()
    } else {
        date.format("%d/%m/%Y").to_string()
    };

    let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    top.append(&label(&sender, true, &["heading"]));
    if m.has_attachments {
        top.append(&gtk::Image::from_icon_name("mail-attachment-symbolic"));
    }
    crate::snooze::add_mark(&top, m);
    top.append(&gtk::Label::builder().label(date).css_classes(["dim-label", "caption"]).build());
    let subject = if m.subject.is_empty() { tr("(no subject)") } else { &m.subject };
    let b = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .margin_top(6)
        .margin_bottom(6)
        .build();
    b.append(&top);
    b.append(&label(subject, false, &[]));
    b.append(&label(&m.snippet, false, &["dim-label", "caption"]));
    if let Some(chips) = crate::labels::chips(labels, &m.labels, true) {
        b.append(&chips);
    }
    set_bold(b.upcast_ref(), !m.flags.seen);
    b.set_hexpand(true);
    // The text is always the last one: see `thread_view::row_text`.
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    if let Some(a) = avatar {
        content.append(a);
    }
    content.append(&b);
    gtk::ListBoxRow::builder().child(&content).build()
}

fn label(text: &str, expand: bool, classes: &[&str]) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .hexpand(expand)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(classes.iter().map(|s| s.to_string()).collect::<Vec<_>>())
        .build()
}

/// Bold subject for unread messages (the sender already uses "heading").
fn set_bold(w: &gtk::Widget, bold: bool) {
    if let Some(subject) = w.first_child().and_then(|t| t.next_sibling()) {
        let attrs = gtk::pango::AttrList::new();
        if bold {
            attrs.insert(gtk::pango::AttrInt::new_weight(gtk::pango::Weight::Bold));
        }
        if let Ok(l) = subject.downcast::<gtk::Label>() {
            l.set_attributes(Some(&attrs));
        }
    }
}

/// Body of a message: its HTML or, without it, its text.
pub(crate) fn body_view(
    text: &str,
    html: Option<&str>,
    remote_images: bool,
    judge: crate::link_address::Judge,
) -> gtk::Widget {
    if let Some(html) = html {
        return crate::html_view::new(html, remote_images, judge);
    }
    let buffer = gtk::TextBuffer::new(None);
    buffer.set_text(text);
    let tv = gtk::TextView::builder()
        .buffer(&buffer)
        .editable(false)
        .cursor_visible(false)
        .wrap_mode(gtk::WrapMode::WordChar)
        .css_classes([crate::appearance::PLAIN_BODY_CLASS])
        .build();
    scrolled(&tv).upcast()
}

fn scrolled(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder()
        .child(child)
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build()
}

fn toolbar(header: &adw::HeaderBar, content: &impl IsA<gtk::Widget>) -> gtk::Widget {
    let view = adw::ToolbarView::new();
    view.add_top_bar(header);
    view.set_content(Some(content));
    view.upcast()
}
