// SPDX-License-Identifier: GPL-3.0-or-later
//! Warning above a message that looks like phishing or whose sender seems forged.

use crate::run_bg;
use adw::prelude::*;
use gtk::glib;
use rustlook_core::{PhishingLevel, PhishingReason, PhishingReport};
use rustlook_i18n::{tr, trf};
use rustlook_service::Service;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Keeps the list of dangerous sites up to date.
pub fn keep_dangerous_sites(service: &Arc<Service>) {
    let service = service.clone();
    crate::RUNTIME.spawn(async move {
        if let Err(e) = service.load_dangerous_sites() {
            tracing::warn!(error = %e, "could not read the list of dangerous sites");
        }
        // Not while everything else is starting.
        tokio::time::sleep(Duration::from_secs(20)).await;
        const MINUTE: Duration = Duration::from_secs(60);
        let mut next = Instant::now();
        loop {
            // Looked at every minute, so that turning it on in Preferences takes effect right away.
            if service.settings().reading.dangerous_sites && Instant::now() >= next {
                let hours = match service.update_dangerous_sites().await {
                    Ok(_) => 24,
                    Err(e) => {
                        tracing::warn!(error = %e, "could not update the list of dangerous sites");
                        1
                    }
                };
                next = Instant::now() + MINUTE * 60 * hours;
            }
            tokio::time::sleep(MINUTE).await;
        }
    });
}

/// Text and HTML of a message that had to be decrypted.
pub type Opened = (Option<String>, Option<String>);

/// Place of the warning in the reader. It stays hidden while there is nothing to say.
#[derive(Clone)]
pub struct Notice {
    pub area: gtk::Box,
    service: Arc<Service>,
    message_id: i64,
    /// Number of the last check: the result of an earlier one is discarded.
    last: Rc<Cell<u32>>,
}

impl Notice {
    pub fn new(service: &Arc<Service>, message_id: i64) -> Self {
        let area = gtk::Box::builder().visible(false).build();
        Self { area, service: service.clone(), message_id, last: Rc::default() }
    }

    /// Examines the message in the background and shows the warning, if there is any. `opened`
    /// replaces the stored body.
    pub fn check(&self, opened: Option<Opened>) {
        if !self.service.settings().reading.phishing_warnings {
            return;
        }
        let this = self.last.get() + 1;
        self.last.set(this);
        let (n, svc, id) = (self.clone(), self.service.clone(), self.message_id);
        glib::spawn_future_local(async move {
            let report = run_bg(async move {
                let opened = opened.as_ref().map(|(t, h)| (t.as_deref(), h.as_deref()));
                svc.phishing_report_with(id, opened).map_err(|e| e.to_string())
            })
            .await;
            if n.last.get() != this {
                return;
            }
            let report = report.unwrap_or_else(|e| {
                tracing::warn!(error = %e, "could not check the message for phishing");
                None
            });
            while let Some(c) = n.area.first_child() {
                n.area.remove(&c);
            }
            if let Some(r) = &report {
                n.area.append(&banner(r));
            }
            n.area.set_visible(report.is_some());
        });
    }
}

fn describe(r: &PhishingReason) -> String {
    match r {
        PhishingReason::SenderNotVerified { domain } => {
            trf!("Your mail server could not confirm that it comes from {domain}.", domain = domain)
        }
        PhishingReason::NameShowsOtherAddress { shown, actual } => trf!(
            "The sender's name says {shown}, but the real address is {actual}.",
            shown = shown,
            actual = actual
        ),
        PhishingReason::ContactOtherAddress { name, actual } => trf!(
            "It uses the name of your contact {name}, but {actual} is not one of their addresses.",
            name = name,
            actual = actual
        ),
        PhishingReason::LookalikeSender { domain, imitates } => trf!(
            "The sender's domain, {domain}, imitates {imitates}.",
            domain = domain,
            imitates = imitates
        ),
        PhishingReason::LookalikeLink { domain, imitates } => trf!(
            "A link goes to {domain}, which imitates {imitates}.",
            domain = domain,
            imitates = imitates
        ),
        PhishingReason::MisleadingLink { shown, actual } => {
            trf!("A link shows {shown}, but opens {actual}.", shown = shown, actual = actual)
        }
        PhishingReason::LinkToIp { host } => {
            trf!("A link goes to a numeric address ({host}) instead of a site.", host = host)
        }
        PhishingReason::PasswordForm => tr("It asks for a password inside the message.").into(),
        PhishingReason::ReplyElsewhere { address } => {
            trf!("Replies would go to {address}.", address = address)
        }
    }
}

fn banner(r: &PhishingReport) -> gtk::Widget {
    let (icon, class, title, advice) = match r.level {
        PhishingLevel::Danger => (
            "dialog-warning-symbolic",
            "error",
            tr("This message may be a scam"),
            tr("Do not open its links, reply or give any details."),
        ),
        PhishingLevel::Caution => (
            "dialog-warning-symbolic",
            "warning",
            tr("Be careful with this message"),
            tr("Check who sends it before opening links or giving details."),
        ),
    };
    let label = |text: &str, classes: &[&str]| {
        gtk::Label::builder()
            .label(text)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .xalign(0.0)
            .css_classes(classes)
            .build()
    };
    let texts = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .hexpand(true)
        .margin_top(8)
        .margin_bottom(8)
        .margin_end(10)
        .build();
    texts.append(&label(title, &["heading", class]));
    for reason in &r.reasons {
        texts.append(&label(&format!("• {}", describe(reason)), &[]));
    }
    texts.append(&label(advice, &["dim-label"]));
    let image = gtk::Image::builder()
        .icon_name(icon)
        .css_classes([class])
        .valign(gtk::Align::Start)
        .margin_start(10)
        .margin_top(10)
        .build();
    let row = gtk::Box::builder().spacing(8).css_classes(["card"]).hexpand(true).build();
    row.append(&image);
    row.append(&texts);
    row.upcast()
}
