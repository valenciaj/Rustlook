// SPDX-License-Identifier: GPL-3.0-or-later
//! Dialog to add and edit an account: IMAP/SMTP or JMAP with a password, or Google/Microsoft with
//! sign-in in the browser (OAuth).

use crate::icons::RowIcon;
use crate::{run_bg, show_main};
use adw::prelude::*;
use rustlook_core::{
    Account, Address, AuthMethod, AutoReply, JmapLogin, JmapServer, NewAccount, OAuthProvider,
    Security, ServerConfig,
};
use rustlook_i18n::{tr, trf};
use rustlook_service::Service;
use std::sync::Arc;

struct ServerRows {
    host: adw::EntryRow,
    port: adw::SpinRow,
    security: adw::ComboRow,
}

impl ServerRows {
    fn new(group: &adw::PreferencesGroup, default_port: f64, default_security: u32) -> Self {
        let host = adw::EntryRow::builder()
            .title(tr("Server"))
            .build()
            .with_icon("network-server-symbolic");
        let port = adw::SpinRow::with_range(1.0, 65535.0, 1.0)
            .with_icon("network-transmit-receive-symbolic");
        port.set_title(tr("Port"));
        port.set_value(default_port);
        let security = adw::ComboRow::builder()
            .title(tr("Security"))
            .model(&gtk::StringList::new(&["TLS", "STARTTLS"]))
            .selected(default_security)
            .build()
            .with_icon("channel-secure-symbolic");
        group.add(&host);
        group.add(&port);
        group.add(&security);
        Self { host, port, security }
    }

    fn fill(&self, c: &ServerConfig) {
        self.host.set_text(&c.host);
        self.port.set_value(c.port.into());
        self.security.set_selected(match c.security {
            Security::Tls => 0,
            Security::Starttls => 1,
        });
    }

    fn config(&self, username: &str) -> ServerConfig {
        ServerConfig {
            host: self.host.text().trim().to_string(),
            port: self.port.value() as u16,
            security: if self.security.selected() == 0 {
                Security::Tls
            } else {
                Security::Starttls
            },
            username: username.to_string(),
        }
    }
}

/// Server of an account that uses JMAP.
struct JmapRows {
    url: adw::EntryRow,
    login: adw::ComboRow,
}

impl JmapRows {
    fn new(group: &adw::PreferencesGroup) -> Self {
        let url = adw::EntryRow::builder()
            .title(tr("Server address"))
            .build()
            .with_icon("network-server-symbolic");
        let login = adw::ComboRow::builder()
            .title(tr("Sign in with"))
            .subtitle(tr(
                "Some providers, like Fastmail, ask for an API token created on their website",
            ))
            .model(&gtk::StringList::new(&[tr("Password"), tr("API token")]))
            .build()
            .with_icon("dialog-password-symbolic");
        group.add(&url);
        group.add(&login);
        Self { url, login }
    }

    fn set_login(&self, login: JmapLogin) {
        self.login.set_selected(match login {
            JmapLogin::Password => 0,
            JmapLogin::Token => 1,
        });
    }

    fn server(&self, username: &str) -> JmapServer {
        JmapServer {
            url: self.url.text().trim().to_string(),
            username: username.to_string(),
            login: if self.login.selected() == 1 { JmapLogin::Token } else { JmapLogin::Password },
        }
    }
}

/// Adds an account (`existing` = `None`) or edits an existing one. On save, rebuilds the main
/// window.
pub fn present(window: &adw::ApplicationWindow, service: &Arc<Service>, existing: Option<Account>) {
    let page = adw::PreferencesPage::new();
    let oauth = existing.as_ref().and_then(|a| match a.auth {
        AuthMethod::OAuth { provider } => Some(provider),
        AuthMethod::Password => None,
    });

    let account = adw::PreferencesGroup::builder()
        .title(tr("Account"))
        .description(match oauth {
            Some(p) => trf!("Signed in with {}.", p.label()),
            None => String::new(),
        })
        .build();
    let name = adw::EntryRow::builder().title(tr("Name")).build().with_icon("user-info-symbolic");
    let email = adw::EntryRow::builder().title("Email").build().with_icon("mail-unread-symbolic");
    account.add(&name);
    account.add(&email);
    page.add(&account);

    let providers = adw::PreferencesGroup::builder()
        .title(tr("Sign in with"))
        .description(tr("With the name and email above."))
        .visible(existing.is_none())
        .build();
    let provider_rows: Vec<(OAuthProvider, adw::ActionRow)> = OAuthProvider::ALL
        .into_iter()
        .map(|p| {
            let available = service.oauth_available(p);
            let subtitle = match (p, available) {
                (_, false) => tr("Client ID missing: Preferences → Cloud accounts"),
                (OAuthProvider::Google, true) => tr("Gmail and Google Workspace"),
                (OAuthProvider::Microsoft, true) => tr("Outlook.com and Microsoft 365"),
            };
            let row = adw::ActionRow::builder()
                .title(p.label())
                .subtitle(subtitle)
                .activatable(available)
                .sensitive(available)
                .build()
                .with_icon("web-browser-symbolic");
            row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
            providers.add(&row);
            (p, row)
        })
        .collect();
    page.add(&providers);

    let login = adw::PreferencesGroup::builder()
        .title(if existing.is_none() { tr("Or with username and password") } else { tr("Access") })
        .visible(oauth.is_none())
        .build();
    let username = adw::EntryRow::builder()
        .title(tr("Username (if not the email)"))
        .build()
        .with_icon("avatar-default-symbolic");
    let password = adw::PasswordEntryRow::builder()
        .title(tr("Password"))
        .build()
        .with_icon("dialog-password-symbolic");
    let protocol = adw::ComboRow::builder()
        .title(tr("Protocol"))
        .subtitle(tr("Few servers have JMAP"))
        .model(&gtk::StringList::new(&["IMAP + SMTP", "JMAP"]))
        .build()
        .with_icon("mail-send-receive-symbolic");
    login.add(&protocol);
    login.add(&username);
    login.add(&password);
    page.add(&login);

    let imap_group = adw::PreferencesGroup::builder().title(tr("Incoming (IMAP)")).build();
    let imap = ServerRows::new(&imap_group, 993.0, 0);
    page.add(&imap_group);
    let smtp_group = adw::PreferencesGroup::builder().title(tr("Outgoing (SMTP)")).build();
    let smtp = ServerRows::new(&smtp_group, 587.0, 1);
    page.add(&smtp_group);
    let jmap_group = adw::PreferencesGroup::builder()
        .title(tr("Server (JMAP)"))
        .description(tr("It receives and sends."))
        .build();
    let jmap = JmapRows::new(&jmap_group);
    page.add(&jmap_group);
    let show_servers = {
        let (protocol, username, password) = (protocol.clone(), username.clone(), password.clone());
        let (jmap_login, editing) = (jmap.login.clone(), existing.is_some());
        move || {
            // On OAuth accounts the servers are the provider's.
            let uses_jmap = oauth.is_none() && protocol.selected() == 1;
            let token = uses_jmap && jmap_login.selected() == 1;
            imap_group.set_visible(oauth.is_none() && !uses_jmap);
            smtp_group.set_visible(oauth.is_none() && !uses_jmap);
            jmap_group.set_visible(uses_jmap);
            username.set_visible(!token);
            password.set_title(match (token, editing) {
                (false, false) => tr("Password"),
                (false, true) => tr("New password (empty = keep the current one)"),
                (true, false) => tr("API token"),
                (true, true) => tr("New API token (empty = keep the current one)"),
            });
        }
    };

    let aliases = crate::aliases::Editor::new(
        &existing.as_ref().and_then(|a| service.store().aliases(a.id).ok()).unwrap_or_default(),
    );
    page.add(&aliases.group);

    let sig_group = adw::PreferencesGroup::builder()
        .title(tr("Signature"))
        .description(tr("Added at the end of the messages you write from this account."))
        .build();
    let sig_buffer = gtk::TextBuffer::new(None);
    let sig_view = gtk::TextView::builder()
        .buffer(&sig_buffer)
        .wrap_mode(gtk::WrapMode::WordChar)
        .top_margin(8)
        .bottom_margin(8)
        .left_margin(8)
        .right_margin(8)
        .height_request(80)
        .css_classes(["card"])
        .build();
    sig_group.add(&sig_view);
    page.add(&sig_group);

    // ---------- Auto-reply ----------
    let ar_group = adw::PreferencesGroup::builder()
        .title(tr("Auto-reply"))
        .description(match oauth {
            Some(p) => trf!(
                "Stored at {}: it replies even when Rustlook is closed.{}",
                p.label(),
                if p == OAuthProvider::Microsoft {
                    tr(" Microsoft does not use the subject.")
                } else {
                    ""
                }
            ),
            None => tr("Replies to new mail while Rustlook is open. It does not answer lists or \
                automatic messages, and replies at most once every 4 days per sender.")
            .to_string(),
        })
        .build();
    let ar_enabled = adw::SwitchRow::builder()
        .title(tr("Enabled"))
        .build()
        .with_icon("system-shutdown-symbolic");
    let ar_subject = adw::EntryRow::builder()
        .title(tr("Subject (empty: “Re: …” of the original)"))
        .build()
        .with_icon("insert-text-symbolic");
    let ar_until = adw::EntryRow::builder()
        .title(tr("Until (YYYY-MM-DD, optional)"))
        .build()
        .with_icon("x-office-calendar-symbolic");
    let ar_buffer = gtk::TextBuffer::new(None);
    let ar_view = gtk::TextView::builder()
        .buffer(&ar_buffer)
        .wrap_mode(gtk::WrapMode::WordChar)
        .top_margin(8)
        .bottom_margin(8)
        .left_margin(8)
        .right_margin(8)
        .height_request(80)
        .css_classes(["card"])
        .margin_top(12)
        .build();
    ar_group.add(&ar_enabled);
    ar_group.add(&ar_subject);
    ar_group.add(&ar_until);
    ar_group.add(&ar_view);
    page.add(&ar_group);

    if let Some(a) = &existing {
        sig_buffer.set_text(a.signature.as_deref().unwrap_or_default());
        if let Ok(ar) = service.store().autoreply(a.id) {
            ar_enabled.set_active(ar.enabled);
            ar_subject.set_text(&ar.subject);
            ar_until.set_text(&ar.until.map(|d| d.to_string()).unwrap_or_default());
            ar_buffer.set_text(&ar.body);
        }
        name.set_text(&a.display_name);
        email.set_text(&a.email);
        let user = a.jmap.as_ref().map_or(&a.imap.username, |j| &j.username);
        if *user != a.email {
            username.set_text(user);
        }
        if let Some(j) = &a.jmap {
            protocol.set_selected(1);
            jmap.url.set_text(&j.url);
            jmap.set_login(j.login);
        } else {
            imap.fill(&a.imap);
            smtp.fill(&a.smtp);
        }
    }
    show_servers();
    for row in [&protocol, &jmap.login] {
        let show_servers = show_servers.clone();
        row.connect_selected_notify(move |_| show_servers());
    }
    let reauth = adw::ActionRow::builder()
        .title(tr("Reauthorise"))
        .subtitle(tr("If you changed your password or withdrew Rustlook's access"))
        .activatable(true)
        .visible(oauth.is_some())
        .build()
        .with_icon("dialog-password-symbolic");
    reauth.add_suffix(&gtk::Image::from_icon_name("view-refresh-symbolic"));
    account.add(&reauth);

    // While typing the email, suggest the domain's imap./smtp. servers, unless the user has
    // already changed them by hand.
    {
        let (ih, sh) = (imap.host.clone(), smtp.host.clone());
        let jmap = JmapRows { url: jmap.url.clone(), login: jmap.login.clone() };
        let last = std::cell::RefCell::new(String::new());
        email.connect_changed(move |e| {
            let text = e.text();
            let Some((_, domain)) = text.split_once('@') else { return };
            let mut last = last.borrow_mut();
            for (row, prefix) in [(&ih, "imap"), (&sh, "smtp")] {
                let current = row.text();
                if current.is_empty() || current == format!("{prefix}.{last}") {
                    row.set_text(&format!("{prefix}.{domain}"));
                }
            }
            let current = jmap.url.text();
            if current.is_empty() || current == JmapServer::suggested(&format!("@{last}")).url {
                let suggested = JmapServer::suggested(&text);
                jmap.url.set_text(&suggested.url);
                jmap.set_login(suggested.login);
            }
            *last = domain.to_string();
        });
    }

    let error = gtk::Label::builder().wrap(true).css_classes(["error"]).visible(false).build();
    let editing = existing.as_ref().map(|a| a.id);
    let save = gtk::Button::builder()
        .label(if editing.is_some() { tr("Save") } else { tr("Add") })
        .css_classes(["suggested-action"])
        .build();
    let header = adw::HeaderBar::new();
    header.pack_end(&save);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(&page);
    content.append(&error);
    page.set_vexpand(true);
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&content));

    let dialog = adw::Dialog::builder()
        .title(if editing.is_some() { tr("Edit account") } else { tr("Add account") })
        .content_width(480)
        .content_height(640)
        .child(&view)
        .build();

    // Signature, auto-reply and aliases as they are in the form.
    let extras = {
        let (sig_buffer, ar_until, ar_enabled, ar_subject, ar_buffer) = (
            sig_buffer.clone(),
            ar_until.clone(),
            ar_enabled.clone(),
            ar_subject.clone(),
            ar_buffer.clone(),
        );
        let (aliases, email) = (aliases.clone(), email.clone());
        move || -> Result<(String, AutoReply, Vec<Address>), String> {
            let aliases = aliases.read(email.text().trim()).map_err(|e| e.to_string())?;
            let signature = sig_buffer
                .text(&sig_buffer.start_iter(), &sig_buffer.end_iter(), false)
                .to_string();
            let until = match ar_until.text().trim() {
                "" => None,
                t => Some(
                    t.parse::<chrono::NaiveDate>()
                        .map_err(|_| tr("The auto-reply date must be YYYY-MM-DD.").to_string())?,
                ),
            };
            let autoreply = AutoReply {
                enabled: ar_enabled.is_active(),
                subject: ar_subject.text().trim().to_string(),
                body: ar_buffer
                    .text(&ar_buffer.start_iter(), &ar_buffer.end_iter(), false)
                    .to_string(),
                until,
            };
            Ok((signature, autoreply, aliases))
        }
    };

    // ---------- Adding with Google / Microsoft ----------
    for (provider, row) in provider_rows {
        let (w, svc, d, error, extras) =
            (window.clone(), service.clone(), dialog.clone(), error.clone(), extras.clone());
        let (name, email) = (name.clone(), email.clone());
        row.connect_activated(move |row| {
            let email_text = email.text().trim().to_string();
            if !email_text.contains('@') {
                error.set_label(tr("Enter the account's email first."));
                error.set_visible(true);
                return;
            }
            let display = match name.text().trim() {
                "" => email_text.split('@').next().unwrap_or_default().to_string(),
                n => n.to_string(),
            };
            let (signature, autoreply, aliases) = match extras() {
                Ok(x) => x,
                Err(e) => {
                    error.set_label(&e);
                    error.set_visible(true);
                    return;
                }
            };
            let (imap, smtp) = provider.servers(&email_text);
            let new = NewAccount {
                display_name: display,
                email: email_text.clone(),
                imap,
                smtp,
                auth: AuthMethod::OAuth { provider },
                jmap: None,
            };
            let (w, svc, d, error, row) =
                (w.clone(), svc.clone(), d.clone(), error.clone(), row.clone());
            row.set_sensitive(false);
            error.set_visible(false);
            gtk::glib::spawn_future_local(async move {
                let res = async {
                    let tokens =
                        crate::oauth_login::authorize(&d, &svc, provider, &email_text).await?;
                    let s = svc.clone();
                    run_bg(async move {
                        let account =
                            s.add_oauth_account(&new, &tokens).await.map_err(|e| e.to_string())?;
                        s.store()
                            .set_signature(account.id, Some(&signature))
                            .map_err(|e| e.to_string())?;
                        s.store().set_aliases(account.id, &aliases).map_err(|e| e.to_string())?;
                        s.set_autoreply(account.id, &autoreply).await.map_err(|e| e.to_string())
                    })
                    .await
                }
                .await;
                match res {
                    Ok(()) => {
                        d.close();
                        show_main(&w, &svc);
                    }
                    Err(e) => {
                        error.set_label(&e);
                        error.set_visible(true);
                        row.set_sensitive(true);
                    }
                }
            });
        });
    }

    // ---------- Reauthorising an OAuth account ----------
    if let (Some(account), Some(provider)) = (existing.clone(), oauth) {
        let (svc, d, error) = (service.clone(), dialog.clone(), error.clone());
        reauth.connect_activated(move |row| {
            let (svc, d, error, row, account) =
                (svc.clone(), d.clone(), error.clone(), row.clone(), account.clone());
            row.set_sensitive(false);
            gtk::glib::spawn_future_local(async move {
                let res = async {
                    let tokens =
                        crate::oauth_login::authorize(&d, &svc, provider, &account.email).await?;
                    let s = svc.clone();
                    run_bg(async move { s.save_tokens(&account, &tokens).await })
                        .await
                        .map_err(|e| e.to_string())
                }
                .await;
                row.set_sensitive(true);
                match res {
                    Ok(()) => {
                        error.set_visible(false);
                        row.set_title(tr("Authorised again"));
                    }
                    Err(e) => {
                        error.set_label(&e);
                        error.set_visible(true);
                    }
                }
            });
        });
    }

    let (w, svc, d) = (window.clone(), service.clone(), dialog.clone());
    save.connect_clicked(move |btn| {
        let email_text = email.text().trim().to_string();
        let user = match username.text().trim() {
            "" => email_text.clone(),
            u => u.to_string(),
        };
        let uses_jmap = protocol.selected() == 1;
        let (imap, smtp) =
            if uses_jmap { Default::default() } else { (imap.config(&user), smtp.config(&user)) };
        let new = NewAccount {
            auth: Default::default(),
            display_name: name.text().trim().to_string(),
            email: email_text,
            imap,
            smtp,
            jmap: uses_jmap.then(|| jmap.server(&user)),
        };
        let pw = password.text().to_string();
        let (signature, autoreply, aliases) = match extras() {
            Ok(x) => x,
            Err(e) => {
                error.set_label(&e);
                error.set_visible(true);
                return;
            }
        };
        let (w, svc, d, btn, error) =
            (w.clone(), svc.clone(), d.clone(), btn.clone(), error.clone());
        btn.set_sensitive(false);
        gtk::glib::spawn_future_local(async move {
            let s = svc.clone();
            let res = run_bg(async move {
                let account = match editing {
                    Some(id) => s.update_account(id, &new, Some(&pw)).await,
                    None => s.add_account(&new, &pw).await,
                }
                .map_err(|e| e.to_string())?;
                s.store().set_signature(account.id, Some(&signature)).map_err(|e| e.to_string())?;
                s.store().set_aliases(account.id, &aliases).map_err(|e| e.to_string())?;
                s.set_autoreply(account.id, &autoreply).await.map_err(|e| e.to_string())
            })
            .await;
            match res {
                Ok(_) => {
                    d.close();
                    show_main(&w, &svc);
                }
                Err(e) => {
                    error.set_label(&e);
                    error.set_visible(true);
                    btn.set_sensitive(true);
                }
            }
        });
    });

    dialog.present(Some(window));
}
