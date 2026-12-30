// SPDX-License-Identifier: GPL-3.0-or-later
//! News (RSS/Atom), as in Thunderbird: feeds by folder on the left, items in the centre and
//! the item on the right (summary or web page).

use crate::icons::RowIcon;
use crate::notifications;
use crate::shortcuts::{self, Command, Scope};
use adw::prelude::*;
use gtk::{gio, glib};
use rustlook_core::config::FeedOpen;
use rustlook_core::{Feed, FeedFilter, FeedItem, FeedRefresh, FeedUpdate};
use rustlook_i18n::{tr, trf};
use rustlook_service::Service;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
#[cfg(target_os = "linux")]
use webkit::prelude::*;

const LIST_LIMIT: u32 = 1000;

/// What is shown in the centre list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    All,
    Starred,
    Feed(i64),
}

struct FeedsView {
    service: Arc<Service>,
    toasts: adw::ToastOverlay,
    sidebar: gtk::ListBox,
    /// Source of each sidebar row (`None` = folder title).
    sources: RefCell<Vec<Option<Source>>>,
    source: Cell<Source>,
    list: gtk::ListBox,
    list_page: adw::NavigationPage,
    items: RefCell<Vec<FeedItem>>,
    filter: gtk::DropDown,
    search: gtk::SearchEntry,
    reader: gtk::Box,
    reader_page: adw::NavigationPage,
    current: Cell<Option<i64>>,
    actions: gtk::Box,
    star: gtk::Button,
    web_toggle: gtk::ToggleButton,
    feed_settings: gtk::Button,
    spinner: gtk::Spinner,
    refresh: gtk::Button,
    inner: adw::NavigationSplitView,
    outer: adw::NavigationSplitView,
}

fn fmt_date(d: chrono::DateTime<chrono::Utc>) -> String {
    let d = d.with_timezone(&chrono::Local);
    if d.date_naive() == chrono::Local::now().date_naive() {
        d.format("%H:%M").to_string()
    } else {
        d.format("%d/%m/%Y").to_string()
    }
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

fn bold(l: &gtk::Label, on: bool) {
    let attrs = gtk::pango::AttrList::new();
    if on {
        attrs.insert(gtk::pango::AttrInt::new_weight(gtk::pango::Weight::Bold));
    }
    l.set_attributes(Some(&attrs));
}

fn scrolled(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder()
        .child(child)
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build()
}

fn toolbar(header: &adw::HeaderBar, content: &impl IsA<gtk::Widget>) -> adw::ToolbarView {
    let view = adw::ToolbarView::new();
    view.add_top_bar(header);
    view.set_content(Some(content));
    view
}

fn source_row(icon: &str, title: &str, count: u32, error: Option<&str>) -> gtk::ListBoxRow {
    let b = gtk::Box::builder().spacing(8).margin_top(4).margin_bottom(4).build();
    b.append(&gtk::Image::from_icon_name(icon));
    let t = label(title, true, &[]);
    bold(&t, count > 0);
    b.append(&t);
    if let Some(e) = error {
        b.append(
            &gtk::Image::builder()
                .icon_name("dialog-warning-symbolic")
                .tooltip_text(e)
                .css_classes(["warning"])
                .build(),
        );
    }
    if count > 0 {
        b.append(
            &gtk::Label::builder().label(count.to_string()).css_classes(["dim-label"]).build(),
        );
    }
    gtk::ListBoxRow::builder().child(&b).build()
}

fn folder_row(name: &str) -> gtk::ListBoxRow {
    gtk::ListBoxRow::builder()
        .child(&label(name, true, &["heading", "dim-label"]))
        .selectable(false)
        .activatable(false)
        .margin_top(8)
        .build()
}

fn item_row(i: &FeedItem, feed: Option<&str>) -> gtk::ListBoxRow {
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    top.append(&label(feed.unwrap_or_default(), true, &["caption", "dim-label"]));
    if i.is_starred {
        top.append(&gtk::Image::from_icon_name("starred-symbolic"));
    }
    top.append(
        &gtk::Label::builder()
            .label(fmt_date(i.date))
            .css_classes(["dim-label", "caption"])
            .build(),
    );
    let title = label(if i.title.is_empty() { tr("(untitled)") } else { &i.title }, false, &[]);
    title.set_wrap(true);
    title.set_lines(2);
    bold(&title, !i.is_read);
    let b = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .margin_top(6)
        .margin_bottom(6)
        .build();
    b.append(&top);
    b.append(&title);
    if let Some(a) = &i.author {
        b.append(&label(a, false, &["dim-label", "caption"]));
    }
    gtk::ListBoxRow::builder().child(&b).build()
}

/// The item's web page: with JavaScript (like a browser), but new windows open in the system
/// browser.
#[cfg(target_os = "linux")]
fn web_page(url: &str) -> gtk::Widget {
    let settings = webkit::Settings::builder()
        .enable_developer_extras(false)
        .media_playback_requires_user_gesture(true)
        .javascript_can_open_windows_automatically(false)
        .build();
    let view = webkit::WebView::builder().settings(&settings).vexpand(true).hexpand(true).build();
    view.connect_decide_policy(|view, decision, kind| {
        if kind != webkit::PolicyDecisionType::NewWindowAction {
            return false;
        }
        let uri = decision
            .downcast_ref::<webkit::NavigationPolicyDecision>()
            .and_then(|n| n.navigation_action())
            .and_then(|a| a.request())
            .and_then(|r| r.uri())
            .map(|u| u.to_string())
            .unwrap_or_default();
        decision.ignore();
        if uri.starts_with("http://") || uri.starts_with("https://") {
            let root = view.root().and_then(|r| r.downcast::<gtk::Window>().ok());
            gtk::UriLauncher::new(&uri).launch(root.as_ref(), gio::Cancellable::NONE, |_| {});
        }
        true
    });
    view.load_uri(url);
    crate::link_address::overlay(&view, crate::link_address::no_judge())
}

/// Without WebKitGTK (macOS and Windows), a button that opens the item in the browser.
#[cfg(not(target_os = "linux"))]
fn web_page(url: &str) -> gtk::Widget {
    gtk::LinkButton::builder()
        .uri(url)
        .label(tr("Open in the browser"))
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .vexpand(true)
        .build()
        .upcast()
}

/// Item header (linked title, feed, author and date) + content.
fn summary_html(i: &FeedItem, feed: &str, content: &str) -> String {
    let esc = rustlook_feeds::escape_html;
    let title = if i.title.is_empty() { tr("(untitled)").to_string() } else { esc(&i.title) };
    let title = match &i.link {
        Some(l) => format!("<a href=\"{}\">{title}</a>", esc(l)),
        None => title,
    };
    let date = i.date.with_timezone(&chrono::Local).format("%d/%m/%Y %H:%M");
    let by = i.author.as_deref().map(|a| format!(" · {}", esc(a))).unwrap_or_default();
    format!(
        "<header style=\"border-bottom:1px solid #8884;margin-bottom:12px;padding-bottom:8px\">\
         <h2 style=\"margin:0 0 4px\">{title}</h2>\
         <small style=\"opacity:.7\">{} · {date}{by}</small></header>{content}",
        esc(feed)
    )
}

impl FeedsView {
    fn toast(&self, m: &str) {
        self.toasts.add_toast(adw::Toast::new(m));
    }

    fn feeds(&self) -> Vec<Feed> {
        self.service.store().feeds().unwrap_or_default()
    }

    fn refresh_sidebar(self: &Rc<Self>) {
        let feeds = self.feeds();
        let selected = self.source.get();
        // Selecting a row takes the focus: give it back, or the list's keys would stop working.
        let focus = self.list.root().and_then(|r| r.focus()).filter(|f| f.is_ancestor(&self.list));
        while let Some(r) = self.sidebar.row_at_index(0) {
            self.sidebar.remove(&r);
        }
        let mut sources = vec![];
        let unread: u32 = feeds.iter().map(|f| f.unread).sum();
        self.sidebar.append(&source_row("view-list-symbolic", tr("All news"), unread, None));
        sources.push(Some(Source::All));
        self.sidebar.append(&source_row("starred-symbolic", tr("Starred news"), 0, None));
        sources.push(Some(Source::Starred));
        let mut folder: Option<Option<String>> = None;
        for f in &feeds {
            if folder.as_ref() != Some(&f.folder) {
                if let Some(name) = &f.folder {
                    self.sidebar.append(&folder_row(name));
                    sources.push(None);
                }
                folder = Some(f.folder.clone());
            }
            let icon = if f.paused {
                "media-playback-pause-symbolic"
            } else {
                "application-rss+xml-symbolic"
            };
            self.sidebar.append(&source_row(icon, &f.title, f.unread, f.last_error.as_deref()));
            sources.push(Some(Source::Feed(f.id)));
        }
        let idx = sources.iter().position(|s| *s == Some(selected)).unwrap_or(0);
        *self.sources.borrow_mut() = sources;
        if let Some(r) = self.sidebar.row_at_index(idx as i32) {
            self.sidebar.select_row(Some(&r));
        }
        if let Some(f) = focus {
            f.grab_focus();
        }
    }

    fn filter(&self) -> FeedFilter {
        match self.filter.selected() {
            1 => FeedFilter::Unread,
            _ => FeedFilter::All,
        }
    }

    fn refresh_list(self: &Rc<Self>) {
        let feeds = self.feeds();
        let name = |id: i64| feeds.iter().find(|f| f.id == id).map(|f| f.title.clone());
        let q = self.search.text();
        let (feed, filter, title) = match self.source.get() {
            Source::All => (None, self.filter(), tr("All news").to_string()),
            Source::Starred => (None, FeedFilter::Starred, tr("Starred news").to_string()),
            Source::Feed(id) => (Some(id), self.filter(), name(id).unwrap_or_default()),
        };
        self.list_page.set_title(&title);
        self.feed_settings.set_visible(matches!(self.source.get(), Source::Feed(_)));
        let items = self
            .service
            .store()
            .feed_items(feed, filter, Some(q.as_str()), LIST_LIMIT)
            .unwrap_or_default();
        while let Some(r) = self.list.row_at_index(0) {
            self.list.remove(&r);
        }
        for i in &items {
            let n = if feed.is_none() { name(i.feed_id) } else { None };
            self.list.append(&item_row(i, n.as_deref()));
        }
        let keep = self.current.get().and_then(|c| items.iter().position(|i| i.id == c));
        *self.items.borrow_mut() = items;
        match keep {
            // Select again without reopening (or marking as read).
            Some(i) => {
                if let Some(r) = self.list.row_at_index(i as i32) {
                    self.list.select_row(Some(&r));
                }
            }
            None => self.show_empty(),
        }
    }

    fn refresh_all(self: &Rc<Self>) {
        self.refresh_sidebar();
        self.refresh_list();
    }

    fn show_empty(&self) {
        self.current.set(None);
        self.actions.set_sensitive(false);
        self.clear_reader();
        let page = if self.feeds().is_empty() {
            adw::StatusPage::builder()
                .icon_name("application-rss+xml-symbolic")
                .title(tr("No feeds"))
                .description(tr(
                    "Subscribe with the + button (a website address works too) or import an \
                        OPML list.",
                ))
                .build()
        } else {
            adw::StatusPage::builder()
                .icon_name("application-rss+xml-symbolic")
                .title(tr("Choose a news item"))
                .build()
        };
        page.set_vexpand(true);
        self.reader.append(&page);
    }

    fn clear_reader(&self) {
        while let Some(c) = self.reader.first_child() {
            self.reader.remove(&c);
        }
    }

    fn open(self: &Rc<Self>, i: &FeedItem) {
        let cfg = self.service.settings().feeds;
        self.current.set(Some(i.id));
        self.actions.set_sensitive(true);
        self.star.set_icon_name(if i.is_starred {
            "starred-symbolic"
        } else {
            "non-starred-symbolic"
        });
        let text = if i.is_starred { tr("Unstar") } else { tr("Star") };
        shortcuts::tooltip(&self.star, text, Command::FeedStar);
        self.reader_page.set_title(&i.title);
        if cfg.mark_read_on_open && !i.is_read {
            let _ = self.service.store().set_feed_item_read(i.id, true);
            self.mark_row(i.id, |it| it.is_read = true);
            self.refresh_sidebar();
            if let Some(row) = self.list.selected_row() {
                row.grab_focus();
            }
        }
        self.show_current();
        self.inner.set_show_content(true);
    }

    /// Draws the open item as a summary or as a web page.
    fn show_current(&self) {
        let Some(id) = self.current.get() else { return };
        let Ok(i) = self.service.store().feed_item(id) else { return };
        self.clear_reader();
        let cfg = self.service.settings().feeds;
        let web = self.web_toggle.is_active();
        let widget: gtk::Widget = match (&i.link, web) {
            (Some(link), true) => web_page(link),
            _ => {
                let feed =
                    self.service.store().feed(i.feed_id).map(|f| f.title).unwrap_or_default();
                let content = self.service.store().feed_item_content(id).unwrap_or_default();
                crate::html_view::new(
                    &summary_html(&i, &feed, &content),
                    cfg.remote_images,
                    crate::link_address::no_judge(),
                )
            }
        };
        self.reader.append(&widget);
    }

    fn mark_row(&self, id: i64, f: impl FnOnce(&mut FeedItem)) {
        // No active borrow when touching the list: selecting a row calls `connect_row_selected`,
        // which reads `items` again.
        let (pos, item) = {
            let mut items = self.items.borrow_mut();
            let Some(pos) = items.iter().position(|i| i.id == id) else { return };
            f(&mut items[pos]);
            (pos, items[pos].clone())
        };
        let name = match self.source.get() {
            Source::Feed(_) => None,
            _ => self.service.store().feed(item.feed_id).ok().map(|f| f.title),
        };
        let row = item_row(&item, name.as_deref());
        if let Some(old) = self.list.row_at_index(pos as i32) {
            let selected = old.is_selected();
            self.list.remove(&old);
            self.list.insert(&row, pos as i32);
            // `current` still points to this item: it is not opened again.
            if selected {
                self.list.select_row(Some(&row));
            }
        }
    }

    fn toggle_star(self: &Rc<Self>) {
        let Some(id) = self.current.get() else { return };
        let Ok(i) = self.service.store().feed_item(id) else { return };
        let _ = self.service.store().set_feed_item_starred(id, !i.is_starred);
        self.mark_row(id, |it| it.is_starred = !i.is_starred);
        self.star.set_icon_name(if i.is_starred {
            "non-starred-symbolic"
        } else {
            "starred-symbolic"
        });
    }

    fn mark_unread(self: &Rc<Self>) {
        let Some(id) = self.current.get() else { return };
        let _ = self.service.store().set_feed_item_read(id, false);
        self.mark_row(id, |it| it.is_read = false);
        self.refresh_sidebar();
    }

    fn delete_current(self: &Rc<Self>) {
        let Some(id) = self.current.get() else { return };
        let pos = self.items.borrow().iter().position(|i| i.id == id);
        if let Err(e) = self.service.store().delete_feed_item(id) {
            return self.toast(&e.to_string());
        }
        self.current.set(None);
        self.refresh_sidebar();
        self.refresh_list();
        // Opens the next one, as when deleting a message.
        if let Some(r) = pos.and_then(|p| self.list.row_at_index(p as i32)) {
            self.list.select_row(Some(&r));
        }
    }

    fn open_in_browser(&self) {
        let Some(id) = self.current.get() else { return };
        let Some(link) = self.service.store().feed_item(id).ok().and_then(|i| i.link) else {
            return self.toast(tr("This item has no link"));
        };
        let root = self.toasts.root().and_then(|r| r.downcast::<gtk::Window>().ok());
        gtk::UriLauncher::new(&link).launch(root.as_ref(), gio::Cancellable::NONE, |_| {});
    }

    /// Checks feeds in the background. `manual`: all of them and with on-screen notices.
    fn check(self: &Rc<Self>, manual: bool) {
        if self.spinner.is_visible() {
            return;
        }
        if manual && self.feeds().is_empty() {
            return self.toast(tr("No feeds yet: add one with +"));
        }
        self.spinner.set_visible(true);
        self.refresh.set_sensitive(false);
        let (v, svc) = (self.clone(), self.service.clone());
        glib::spawn_future_local(async move {
            let res = crate::run_bg(async move {
                if manual { svc.refresh_all_feeds().await } else { svc.refresh_due_feeds().await }
            })
            .await;
            v.spinner.set_visible(false);
            v.refresh.set_sensitive(true);
            match res {
                Ok(r) if r.is_empty() => {}
                Ok(r) => v.checked(&r, manual),
                Err(e) => v.toast(&e.to_string()),
            }
        });
    }

    fn checked(self: &Rc<Self>, r: &[FeedRefresh], manual: bool) {
        let new: u32 = r.iter().map(|x| x.new_items).sum();
        let errors = r.iter().filter(|x| x.error.is_some()).count();
        self.refresh_all();
        if manual {
            let mut m = match new {
                0 => tr("There are no new items").to_string(),
                1 => tr("1 new item").to_string(),
                n => trf!("{n} new items", n = n),
            };
            if errors > 0 {
                m += &trf!(" · {errors} feeds with errors", errors = errors);
            }
            self.toast(&m);
        } else if new > 0 {
            self.notify(r);
        }
    }

    fn notify(&self, checked: &[FeedRefresh]) {
        let notice = match self.service.news_notice(checked) {
            Ok(n) => n,
            Err(e) => return tracing::warn!(error = %e, "could not check the notification rules"),
        };
        let held_back = notifications::held_back(&self.service, &self.toasts);
        let new = notice.urgent + if held_back { 0 } else { notice.normal };
        let title = match new {
            0 => return,
            1 => tr("1 new item").to_string(),
            new => trf!("{new} new items", new = new),
        };
        let usual = gio::NotificationPriority::Normal;
        let priority = notifications::priority(notice.urgent > 0, usual);
        notifications::show("new-items", &title, None, priority);
    }

    fn subscribe_dialog(self: &Rc<Self>) {
        let url = adw::EntryRow::builder()
            .title(tr("Address of the feed or website"))
            .build()
            .with_icon("application-rss+xml-symbolic");
        let folder = adw::EntryRow::builder()
            .title(tr("Folder (optional)"))
            .build()
            .with_icon("folder-symbolic");
        if let Source::Feed(id) = self.source.get()
            && let Some(f) = self.service.store().feed(id).ok().and_then(|f| f.folder)
        {
            folder.set_text(&f);
        }
        let list = gtk::ListBox::builder()
            .css_classes(["boxed-list"])
            .selection_mode(gtk::SelectionMode::None)
            .build();
        list.append(&url);
        list.append(&folder);
        let alert = adw::AlertDialog::builder()
            .heading(tr("Subscribe to a feed"))
            .body(tr(
                "RSS, Atom or JSON Feed. If you enter a website address, its feed is looked up.",
            ))
            .extra_child(&list)
            .build();
        alert.add_responses(&[("cancel", tr("Cancel")), ("add", tr("Subscribe"))]);
        alert.set_response_appearance("add", adw::ResponseAppearance::Suggested);
        alert.set_default_response(Some("add"));
        alert.set_close_response("cancel");
        let v = self.clone();
        alert.connect_response(Some("add"), move |_, _| {
            let (u, f) = (url.text().to_string(), folder.text().to_string());
            let (v, svc) = (v.clone(), v.service.clone());
            v.spinner.set_visible(true);
            glib::spawn_future_local(async move {
                let res = crate::run_bg(async move {
                    let f = Some(f.trim()).filter(|f| !f.is_empty());
                    svc.subscribe_feed(&u, f).await
                })
                .await;
                v.spinner.set_visible(false);
                match res {
                    Ok(feed) => {
                        v.source.set(Source::Feed(feed.id));
                        v.refresh_all();
                        v.toast(&trf!("Subscribed to {}", feed.title));
                    }
                    Err(e) => v.toast(&trf!("Could not subscribe: {e}", e = e)),
                }
            });
        });
        alert.present(Some(&self.toasts));
    }

    fn feed_dialog(self: &Rc<Self>) {
        let Source::Feed(id) = self.source.get() else { return };
        let Ok(f) = self.service.store().feed(id) else { return };
        let title = adw::EntryRow::builder()
            .title(tr("Name"))
            .text(&f.title)
            .build()
            .with_icon("text-x-generic-symbolic");
        let folder = adw::EntryRow::builder()
            .title(tr("Folder"))
            .text(f.folder.as_deref().unwrap_or_default())
            .build()
            .with_icon("folder-symbolic");
        let url = adw::EntryRow::builder()
            .title(tr("Feed address"))
            .text(&f.url)
            .build()
            .with_icon("application-rss+xml-symbolic");
        let minutes = adw::SpinRow::with_range(0.0, 7.0 * 24.0 * 60.0, 5.0)
            .with_icon("view-refresh-symbolic");
        minutes.set_title(tr("Check every (minutes)"));
        minutes.set_subtitle(tr("0 = as in Preferences"));
        minutes.set_value(f.update_minutes.unwrap_or(0) as f64);
        let paused = adw::SwitchRow::builder()
            .title(tr("Paused"))
            .subtitle(tr("Not checked automatically"))
            .active(f.paused)
            .build()
            .with_icon("media-playback-pause-symbolic");
        let list = gtk::ListBox::builder()
            .css_classes(["boxed-list"])
            .selection_mode(gtk::SelectionMode::None)
            .build();
        for r in [
            title.upcast_ref::<gtk::Widget>(),
            folder.upcast_ref(),
            url.upcast_ref(),
            minutes.upcast_ref(),
            paused.upcast_ref(),
        ] {
            list.append(r);
        }
        let mut body = match f.last_checked {
            Some(t) => {
                trf!("Last check: {}", t.with_timezone(&chrono::Local).format("%d/%m/%Y %H:%M"))
            }
            None => tr("Not checked yet").into(),
        };
        if let Some(e) = &f.last_error {
            body += &format!("\nError: {e}");
        }
        if let Some(site) = &f.site_url {
            body += &trf!("\nWebsite: {site}", site = site);
        }
        let alert = adw::AlertDialog::builder()
            .heading(tr("Feed properties"))
            .body(body)
            .extra_child(&list)
            .build();
        alert.add_responses(&[
            ("delete", tr("Unsubscribe")),
            ("cancel", tr("Cancel")),
            ("save", tr("Save")),
        ]);
        alert.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
        alert.set_response_appearance("save", adw::ResponseAppearance::Suggested);
        alert.set_default_response(Some("save"));
        alert.set_close_response("cancel");
        let v = self.clone();
        alert.connect_response(None, move |_, resp| match resp {
            "save" => {
                let new_url = url.text().trim().to_string();
                let url = if new_url == f.url {
                    None
                } else {
                    match rustlook_core::validate_feed_url(&new_url) {
                        Ok(u) => Some(u),
                        Err(e) => return v.toast(&e.to_string()),
                    }
                };
                let u = FeedUpdate {
                    title: Some(title.text().to_string()),
                    folder: Some(folder.text().to_string()),
                    update_minutes: Some(minutes.value() as u32),
                    paused: Some(paused.is_active()),
                    url,
                };
                // Apart: in the `match`, the store would still be locked when drawing the view again.
                let res = v.service.store().update_feed(id, &u);
                match res {
                    Ok(_) => v.refresh_all(),
                    Err(e) => v.toast(&e.to_string()),
                }
            }
            "delete" => {
                // Apart: in the `match`, the store would still be locked when drawing the view again.
                let res = v.service.store().delete_feed(id);
                match res {
                    Ok(()) => {
                        v.source.set(Source::All);
                        v.refresh_all();
                        v.toast(tr("You have unsubscribed from the feed"));
                    }
                    Err(e) => v.toast(&e.to_string()),
                }
            }
            _ => {}
        });
        alert.present(Some(&self.toasts));
    }

    fn import_opml(self: &Rc<Self>) {
        let filter = gtk::FileFilter::new();
        filter.set_name(Some(tr("OPML lists")));
        filter.add_pattern("*.opml");
        filter.add_pattern("*.xml");
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        let dialog =
            gtk::FileDialog::builder().title(tr("Import feeds (OPML)")).filters(&filters).build();
        let root = self.toasts.root().and_then(|r| r.downcast::<gtk::Window>().ok());
        let v = self.clone();
        dialog.open(root.as_ref(), gio::Cancellable::NONE, move |res| {
            let Ok(file) = res else { return };
            let Some(path) = file.path() else { return };
            let text = match std::fs::read(&path) {
                Ok(b) => String::from_utf8_lossy(&b).into_owned(),
                Err(e) => return v.toast(&trf!("Could not read: {e}", e = e)),
            };
            match v.service.import_opml(&text) {
                Ok(r) => {
                    let mut m = trf!("{} feeds imported", r.added);
                    if r.skipped > 0 {
                        m += &trf!(", {} already there", r.skipped);
                    }
                    if !r.invalid.is_empty() {
                        m += &trf!(", {} invalid", r.invalid.len());
                    }
                    v.toast(&m);
                    v.refresh_all();
                    v.check(false);
                }
                Err(e) => v.toast(&e.to_string()),
            }
        });
    }

    fn export_opml(self: &Rc<Self>) {
        let dialog = gtk::FileDialog::builder()
            .title(tr("Export feeds (OPML)"))
            .initial_name("rustlook-feeds.opml")
            .build();
        let root = self.toasts.root().and_then(|r| r.downcast::<gtk::Window>().ok());
        let v = self.clone();
        dialog.save(root.as_ref(), gio::Cancellable::NONE, move |res| {
            let Ok(file) = res else { return };
            let Some(path) = file.path() else { return };
            let r = v
                .service
                .export_opml()
                .map_err(|e| e.to_string())
                .and_then(|t| std::fs::write(&path, t).map_err(|e| e.to_string()));
            match r {
                Ok(()) => v.toast(tr("Feeds exported")),
                Err(e) => v.toast(&trf!("Could not export: {e}", e = e)),
            }
        });
    }
}

pub fn build(service: &Arc<Service>) -> gtk::Widget {
    let sidebar = gtk::ListBox::builder().css_classes(["navigation-sidebar"]).build();
    let list = gtk::ListBox::builder().css_classes(["navigation-sidebar"]).build();
    let reader = gtk::Box::new(gtk::Orientation::Vertical, 0);

    let refresh = gtk::Button::builder().icon_name("view-refresh-symbolic").build();
    shortcuts::tooltip(&refresh, tr("Get news"), Command::Refresh);
    let spinner = gtk::Spinner::builder().spinning(true).visible(false).build();
    let add = gtk::Button::builder().icon_name("list-add-symbolic").build();
    shortcuts::tooltip(&add, tr("Subscribe to a feed"), Command::New);
    let menu = crate::icons::menu(&[
        ("mail-read-symbolic", tr("Mark all as read"), "feeds.read-all"),
        ("document-open-symbolic", tr("Import OPML…"), "feeds.import"),
        ("document-save-symbolic", tr("Export OPML…"), "feeds.export"),
        ("preferences-system-symbolic", tr("Preferences"), "app.preferences"),
    ]);
    let menu_button = gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .tooltip_text(tr("News menu"))
        .popover(&menu)
        .build();
    let side_header = adw::HeaderBar::new();
    side_header.pack_start(&refresh);
    side_header.pack_start(&spinner);
    side_header.pack_end(&menu_button);
    side_header.pack_end(&add);
    let side_page = adw::NavigationPage::builder()
        .title(tr("News"))
        .child(&toolbar(&side_header, &scrolled(&sidebar)))
        .build();

    let filter = gtk::DropDown::from_strings(&[tr("All"), tr("Unread")]);
    filter.set_tooltip_text(Some(tr("Show")));
    let search =
        gtk::SearchEntry::builder().placeholder_text(tr("Search the news")).hexpand(true).build();
    let search_bar = gtk::SearchBar::builder().child(&search).build();
    search_bar.connect_entry(&search);
    let search_toggle = gtk::ToggleButton::builder().icon_name("system-search-symbolic").build();
    shortcuts::tooltip(&search_toggle, tr("Search"), Command::Search);
    search_toggle
        .bind_property("active", &search_bar, "search-mode-enabled")
        .bidirectional()
        .build();
    let feed_settings = gtk::Button::builder()
        .icon_name("document-properties-symbolic")
        .tooltip_text(tr("Feed properties"))
        .visible(false)
        .build();
    let list_header = adw::HeaderBar::new();
    list_header.pack_start(&filter);
    list_header.pack_end(&search_toggle);
    list_header.pack_end(&feed_settings);
    let list_view = toolbar(&list_header, &scrolled(&list));
    list_view.add_top_bar(&search_bar);
    let list_page = adw::NavigationPage::builder().title(tr("All news")).child(&list_view).build();

    let star = gtk::Button::builder().icon_name("non-starred-symbolic").build();
    shortcuts::tooltip(&star, tr("Star"), Command::FeedStar);
    let unread = gtk::Button::builder().icon_name("mail-unread-symbolic").build();
    shortcuts::tooltip(&unread, tr("Mark as unread"), Command::FeedUnread);
    let delete = gtk::Button::builder().icon_name("user-trash-symbolic").build();
    shortcuts::tooltip(&delete, tr("Delete"), Command::FeedDelete);
    let browser = gtk::Button::builder().icon_name("adw-external-link-symbolic").build();
    shortcuts::tooltip(&browser, tr("Open in the browser"), Command::FeedBrowser);
    let web_toggle = gtk::ToggleButton::builder()
        .icon_name("web-browser-symbolic")
        .active(service.settings().feeds.open_as == FeedOpen::WebPage)
        .build();
    shortcuts::tooltip(
        &web_toggle,
        tr("View the web page instead of the summary"),
        Command::FeedWeb,
    );
    let actions = gtk::Box::builder().spacing(2).sensitive(false).build();
    for w in [star.upcast_ref::<gtk::Widget>(), unread.upcast_ref(), delete.upcast_ref()] {
        actions.append(w);
    }
    let reader_header = adw::HeaderBar::new();
    reader_header.pack_start(&actions);
    reader_header.pack_end(&browser);
    reader_header.pack_end(&web_toggle);
    let reader_page = adw::NavigationPage::builder()
        .title(tr("News item"))
        .child(&toolbar(&reader_header, &reader))
        .build();

    let inner = adw::NavigationSplitView::builder()
        .sidebar(&list_page)
        .content(&reader_page)
        .sidebar_width_fraction(0.4)
        .max_sidebar_width(480.0)
        .build();
    let outer = adw::NavigationSplitView::builder()
        .sidebar(&side_page)
        .content(&adw::NavigationPage::builder().title(tr("News")).child(&inner).build())
        .build();
    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(&outer));

    let view = Rc::new(FeedsView {
        service: service.clone(),
        toasts: toasts.clone(),
        sidebar: sidebar.clone(),
        sources: RefCell::default(),
        source: Cell::new(Source::All),
        list: list.clone(),
        list_page,
        items: RefCell::default(),
        filter: filter.clone(),
        search: search.clone(),
        reader,
        reader_page,
        current: Cell::new(None),
        actions: actions.clone(),
        star: star.clone(),
        web_toggle: web_toggle.clone(),
        feed_settings: feed_settings.clone(),
        spinner,
        refresh: refresh.clone(),
        inner,
        outer,
    });

    {
        let v = view.clone();
        sidebar.connect_row_selected(move |_, row| {
            let Some(row) = row else { return };
            let Some(Some(s)) = v.sources.borrow().get(row.index() as usize).copied() else {
                return;
            };
            if v.source.replace(s) != s {
                v.current.set(None);
                v.refresh_list();
            }
            v.outer.set_show_content(true);
        });
    }
    {
        let v = view.clone();
        list.connect_row_selected(move |_, row| {
            let Some(row) = row else { return };
            let item = v.items.borrow().get(row.index() as usize).cloned();
            if let Some(i) = item
                && v.current.get() != Some(i.id)
            {
                v.open(&i);
            }
        });
    }
    {
        let v = view.clone();
        filter.connect_selected_notify(move |_| v.refresh_list());
        let v = view.clone();
        search.connect_search_changed(move |_| v.refresh_list());
    }
    {
        let v = view.clone();
        refresh.connect_clicked(move |_| v.check(true));
        let v = view.clone();
        add.connect_clicked(move |_| v.subscribe_dialog());
        let v = view.clone();
        feed_settings.connect_clicked(move |_| v.feed_dialog());
        let v = view.clone();
        star.connect_clicked(move |_| v.toggle_star());
        let v = view.clone();
        unread.connect_clicked(move |_| v.mark_unread());
        let v = view.clone();
        delete.connect_clicked(move |_| v.delete_current());
        let v = view.clone();
        browser.connect_clicked(move |_| v.open_in_browser());
        let v = view.clone();
        web_toggle.connect_toggled(move |_| v.show_current());
    }

    // Menu actions.
    let group = gio::SimpleActionGroup::new();
    let action = |name: &str, f: fn(&Rc<FeedsView>)| {
        let a = gio::SimpleAction::new(name, None);
        let v = view.clone();
        a.connect_activate(move |_, _| f(&v));
        group.add_action(&a);
    };
    action("read-all", |v| {
        let src = match v.source.get() {
            Source::Feed(id) => Some(id),
            _ => None,
        };
        // Apart: in the `match`, the store would still be locked when drawing the view again.
        let res = v.service.store().mark_feed_read(src);
        match res {
            Ok(n) => {
                v.refresh_all();
                v.toast(&trf!("{n} marked as read", n = n));
            }
            Err(e) => v.toast(&e.to_string()),
        }
    });
    action("import", |v| v.import_opml());
    action("export", |v| v.export_opml());
    toasts.insert_action_group("feeds", Some(&group));

    {
        let weak = Rc::downgrade(&view);
        shortcuts::on(&toasts, move |command| {
            let Some(v) = weak.upgrade() else { return false };
            match command {
                Command::New => shortcuts::press(&add),
                Command::Refresh => shortcuts::press(&v.refresh),
                Command::Search => {
                    search_toggle.set_active(true);
                    v.search.grab_focus();
                    true
                }
                Command::FeedStar => shortcuts::press(&v.star),
                Command::FeedUnread => shortcuts::press(&unread),
                Command::FeedDelete => shortcuts::press(&delete),
                Command::FeedBrowser => shortcuts::press(&browser),
                Command::FeedWeb => shortcuts::press(&v.web_toggle),
                _ => false,
            }
        });
    }
    shortcuts::on_list(&list, Scope::Feeds);

    view.refresh_all();
    {
        let v = view.clone();
        toasts.connect_map(move |_| v.refresh_all());
        let v = view.clone();
        crate::device_sync::on_change(&toasts, move || v.refresh_all());
    }
    start_auto(&view);
    toasts.upcast()
}

/// Checks at startup (if requested) and, every minute, the feeds that are due.
fn start_auto(view: &Rc<FeedsView>) {
    let cfg = view.service.settings().feeds;
    if cfg.check_on_start && !view.feeds().is_empty() {
        let (v, svc) = (view.clone(), view.service.clone());
        v.spinner.set_visible(true);
        glib::spawn_future_local(async move {
            let res = crate::run_bg(async move { svc.refresh_active_feeds().await }).await;
            v.spinner.set_visible(false);
            match res {
                Ok(r) => v.checked(&r, false),
                Err(e) => tracing::warn!(error = %e, "could not check the news"),
            }
        });
    }
    let v = view.clone();
    glib::timeout_add_seconds_local(60, move || {
        if !v.feeds().is_empty() {
            v.check(false);
        }
        glib::ControlFlow::Continue
    });
}
