// SPDX-License-Identifier: GPL-3.0-or-later
//! Compose window (new message, reply and forward).

use crate::quote_view::QuoteView;
use crate::rich_editor::Editor;
use crate::run_bg;
use crate::shortcuts::{self, Command};
use adw::prelude::*;
use gtk::glib;
use rustlook_core::AttachmentData;
use rustlook_core::config::ComposeFormat;
use rustlook_core::reply::join_addresses;
use rustlook_core::{OutgoingMessage, parse_recipients};
use rustlook_i18n::{tr, trf};
use rustlook_service::Service;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

/// Draws the composer's attachment list, each one with its remove button.
fn refresh_attachments(flow: &gtk::FlowBox, list: &Rc<RefCell<Vec<AttachmentData>>>) {
    flow.remove_all();
    for (i, a) in list.borrow().iter().enumerate() {
        let name = a.filename.clone().unwrap_or_else(|| "adjunto".into());
        let label = format!("{name} ({})", crate::attachments::human_size(a.data.len() as i64));
        let b = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        b.append(&gtk::Image::from_icon_name("mail-attachment-symbolic"));
        b.append(&gtk::Label::new(Some(&label)));
        let remove = gtk::Button::builder()
            .icon_name("window-close-symbolic")
            .tooltip_text(tr("Remove"))
            .css_classes(["flat", "circular"])
            .build();
        let (flow2, list2) = (flow.clone(), list.clone());
        remove.connect_clicked(move |_| {
            list2.borrow_mut().remove(i);
            refresh_attachments(&flow2, &list2);
        });
        b.append(&remove);
        flow.insert(&b, -1);
    }
}

/// Shows the composer. `on_sent` receives the toast to show after sending or scheduling.
/// `draft_id` is the Message-ID of the draft being edited, if any.
pub fn present(
    parent: &impl IsA<gtk::Widget>,
    service: &Arc<Service>,
    account_id: i64,
    mut draft: OutgoingMessage,
    draft_id: Option<String>,
    on_sent: impl Fn(adw::Toast) + 'static,
) {
    // A draft already says whether it asks for one.
    draft.request_receipt |= draft_id.is_none() && service.settings().receipts.request;
    present_dyn(parent.as_ref(), service, account_id, draft, draft_id, Rc::new(on_sent));
}

fn present_dyn(
    parent: &gtk::Widget,
    service: &Arc<Service>,
    account_id: i64,
    mut draft: OutgoingMessage,
    draft_id: Option<String>,
    on_sent: Rc<dyn Fn(adw::Toast)>,
) {
    let parent_widget: gtk::Widget = parent.clone();
    let to = adw::EntryRow::builder().title(tr("To")).text(join_addresses(&draft.to)).build();
    let cc = adw::EntryRow::builder().title(tr("Cc")).text(join_addresses(&draft.cc)).build();
    let bcc = adw::EntryRow::builder().title(tr("Bcc")).text(join_addresses(&draft.bcc)).build();
    let subject = adw::EntryRow::builder().title(tr("Subject")).text(&draft.subject).build();
    let fields = gtk::ListBox::builder()
        .css_classes(["boxed-list"])
        .selection_mode(gtk::SelectionMode::None)
        .build();
    for row in [&to, &cc, &bcc, &subject] {
        fields.append(row);
    }
    for row in [&to, &cc, &bcc] {
        crate::recipients::attach(row, service);
    }

    let buffer = gtk::TextBuffer::new(None);
    // Account signature: on new messages and replies, not when reopening a draft.
    let signature = service.store().account(account_id).ok().and_then(|a| a.signature);
    let body = gtk::TextView::builder()
        .buffer(&buffer)
        .wrap_mode(gtk::WrapMode::WordChar)
        .top_margin(12)
        .bottom_margin(12)
        .left_margin(12)
        .right_margin(12)
        .vexpand(true)
        .build();
    body.add_css_class("card");
    let format = service.settings().compose.format;
    let editor = Editor::attach(&body, format);
    // In plain text there is nothing to keep: the original goes in the text.
    let quote = (format != ComposeFormat::Plain).then(|| QuoteView::new(&mut draft));
    let not_in_text = editor.load(&draft.body_text, draft.body_html.as_deref(), &draft.attachments);
    if let (None, Some(sig)) = (&draft_id, &signature) {
        let sig = signature_block(sig);
        let quotes = draft.in_reply_to.is_some() || !draft.references.is_empty();
        buffer.begin_irreversible_action();
        if quotes {
            buffer.insert(&mut buffer.start_iter(), &sig);
        } else if !draft.body_text.contains(&sig) {
            // The text that a mailto: link brings is part of the message, not a quote.
            buffer.insert(&mut buffer.end_iter(), &sig);
        }
        buffer.end_irreversible_action();
    }
    // Whatever is typed or inserted (templates) goes above the signature and the quote.
    buffer.place_cursor(&buffer.start_iter());
    crate::spelling::attach(&body, service);

    let error =
        gtk::Label::builder().wrap(true).xalign(0.0).css_classes(["error"]).visible(false).build();
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    content.append(&fields);
    content.append(&editor.bar);
    let scroll = gtk::ScrolledWindow::builder().child(&body).vexpand(true).build();
    content.append(&scroll);
    let quoting = quote.as_ref().is_some_and(|q| q.widget.is_visible());
    if let Some(q) = &quote {
        // The original leaves room for some lines.
        scroll.set_min_content_height(if quoting { 140 } else { -1 });
        content.append(&q.widget);
    }
    let attached: Rc<RefCell<Vec<AttachmentData>>> = Rc::new(RefCell::new(not_in_text));
    let att_box = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .column_spacing(6)
        .row_spacing(6)
        .build();
    content.append(&att_box);
    refresh_attachments(&att_box, &attached);
    content.append(&error);
    let area = gtk::Overlay::builder().child(&content).build();

    let send = gtk::Button::builder().label(tr("Send")).css_classes(["suggested-action"]).build();
    let title = match (&draft.in_reply_to, &draft_id) {
        (Some(_), _) => tr("Reply"),
        (None, Some(_)) => tr("Draft"),
        // A forward belongs to a conversation without replying to anyone.
        (None, None) if !draft.references.is_empty() => tr("Forward"),
        _ => tr("New message"),
    };
    let window_title = adw::WindowTitle::new(title, "");
    let header = adw::HeaderBar::builder().title_widget(&window_title).build();
    header.pack_end(&send);
    let attach = gtk::Button::builder().icon_name("mail-attachment-symbolic").build();
    shortcuts::tooltip(&attach, tr("Attach files"), Command::Attach);
    header.pack_start(&attach);
    let link = gtk::Button::builder()
        .icon_name("folder-remote-symbolic")
        .tooltip_text(tr("Insert a link to a file (S3 storage, not encrypted)"))
        .visible(service.settings().storage.enabled)
        .build();
    header.pack_start(&link);
    let templates = gtk::MenuButton::builder()
        .icon_name("insert-text-symbolic")
        .tooltip_text(tr("Templates"))
        .build();
    header.pack_start(&templates);
    // Sign and encrypt (OpenPGP or S/MIME, depending on the account).
    let sign = gtk::ToggleButton::builder().icon_name("document-edit-symbolic").build();
    let encrypt = gtk::ToggleButton::builder().icon_name("channel-secure-symbolic").build();
    header.pack_end(&encrypt);
    header.pack_end(&sign);
    // Send later and "remind me if nobody replies".
    let later = crate::send_later::ComposeOptions::build(service, draft.request_receipt);
    header.pack_end(&later.button);
    {
        let (send, later2) = (send.clone(), Rc::downgrade(&later));
        later.connect_changed(move || {
            let Some(l) = later2.upgrade() else { return };
            send.set_label(if l.send_at().is_some() { tr("Schedule") } else { tr("Send") });
        });
    }
    let method = Rc::new(Cell::new(rustlook_core::CryptoMethod::Pgp));
    apply_crypto_defaults(service, account_id, &sign, &encrypt, &method);
    {
        let popover = gtk::Popover::new();
        templates.set_popover(Some(&popover));
        let (svc, subject, buffer) = (service.clone(), subject.clone(), buffer.clone());
        let sig = signature.clone();
        popover.connect_show(move |p| {
            p.set_child(Some(&templates_menu(p, &svc, &subject, &buffer, sig.as_deref())));
        });
    }
    {
        let add: Rc<dyn Fn(Vec<AttachmentData>)> = {
            let (att_box, attached) = (att_box.clone(), attached.clone());
            Rc::new(move |files| {
                attached.borrow_mut().extend(files);
                refresh_attachments(&att_box, &attached);
            })
        };
        let uploads =
            crate::storage_ui::Uploads::new(service, &buffer, &send, &encrypt, add.clone());
        content.insert_child_after(&uploads.status, Some(&att_box));
        content.insert_child_after(&uploads.notice, Some(&uploads.status));
        {
            let uploads = uploads.clone();
            link.connect_clicked(move |b| {
                let (uploads, button) = (uploads.clone(), b.clone());
                crate::attachments::pick_paths(b, tr("Send as a link"), move |paths| {
                    uploads.clone().share_paths(&button, paths)
                });
            });
        }
        {
            let (add, uploads) = (add.clone(), uploads.clone());
            attach.connect_clicked(move |b| {
                let (add, uploads, button) = (add.clone(), uploads.clone(), b.clone());
                crate::attachments::pick_files(b, move |files| {
                    uploads.clone().offer_links(&button, files, add.clone())
                });
            });
        }
        let (buffer, error, button) = (buffer.clone(), error.clone(), attach.clone());
        crate::drop_files::accept(&area, move |dropped| {
            error.set_label(&dropped.problems());
            error.set_visible(!dropped.failed.is_empty() || !dropped.folders.is_empty());
            for link in &dropped.links {
                buffer.insert_at_cursor(&format!("{link} "));
            }
            uploads.clone().offer_links(&button, dropped.files, add.clone());
        });
    }
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&area));

    let dialog = adw::Dialog::builder()
        .title(title)
        .content_width(640)
        .content_height(if quoting { 820 } else { 620 })
        .child(&view)
        .build();

    // Cursor at the start on replies (above the quote), in "To" if it is new.
    if draft.in_reply_to.is_some() {
        buffer.place_cursor(&buffer.start_iter());
        dialog.set_focus(Some(&body));
    } else {
        dialog.set_focus(Some(&to));
    }

    // Address it goes out from. A reply uses the one the original was sent to.
    let sender = Rc::new(RefCell::new(draft.from.clone().or_else(|| {
        let original = draft.in_reply_to.as_deref()?;
        service.reply_sender(account_id, original).ok().flatten()
    })));

    // Reads the form. For drafts, a mistyped address does not prevent saving.
    let collect: Rc<dyn Fn(bool) -> rustlook_core::Result<OutgoingMessage>> = {
        let (to, cc, bcc, subject, editor, attached) = (
            to.clone(),
            cc.clone(),
            bcc.clone(),
            subject.clone(),
            editor.clone(),
            attached.clone(),
        );
        let (in_reply_to, references) = (draft.in_reply_to.clone(), draft.references.clone());
        let (sign, encrypt, method) = (sign.clone(), encrypt.clone(), method.clone());
        let (sender, service) = (sender.clone(), service.clone());
        let (receipt, quote) = (later.receipt.clone(), quote.clone());
        Rc::new(move |strict: bool| {
            let groups = service.store().contact_groups().unwrap_or_default();
            let addr = |e: &adw::EntryRow| match parse_recipients(&e.text(), &groups) {
                Ok(l) => Ok(l),
                Err(_) if !strict => Ok(Vec::new()),
                Err(err) => Err(err),
            };
            let text = editor.content();
            let text = match &quote {
                Some(q) => q.add_to(text),
                None => text,
            };
            Ok(OutgoingMessage {
                to: addr(&to)?,
                cc: addr(&cc)?,
                bcc: addr(&bcc)?,
                subject: subject.text().to_string(),
                body_text: text.text,
                in_reply_to: in_reply_to.clone(),
                references: references.clone(),
                attachments: attached.borrow().iter().cloned().chain(text.images).collect(),
                security: rustlook_core::SecurityRequest {
                    sign: sign.is_active(),
                    encrypt: encrypt.is_active(),
                    method: method.get(),
                },
                body_html: text.html,
                from: sender.borrow().clone(),
                request_receipt: receipt.is_active(),
            })
        })
    };

    // Draft state: unsaved changes, save in progress and sent.
    let state = Rc::new(DraftState {
        id: RefCell::new(draft_id),
        account: Cell::new(account_id),
        dirty: Cell::new(false),
        saving: Cell::new(false),
        sent: Cell::new(false),
    });
    // "From": only if there are several addresses, counting the aliases.
    let accounts = service.store().accounts().unwrap_or_default();
    let senders = crate::aliases::senders(service, &accounts);
    if senders.len() > 1 {
        let names: Vec<String> = senders.iter().map(|(_, a)| crate::aliases::label(a)).collect();
        let current = sender.borrow().clone();
        // Without a chosen address, the account's main one, which is its first.
        let selected = senders
            .iter()
            .position(|(id, a)| {
                *id == account_id
                    && current.as_ref().is_some_and(|c| a.email.eq_ignore_ascii_case(c))
            })
            .or_else(|| senders.iter().position(|(id, _)| *id == account_id));
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let from = adw::ComboRow::builder()
            .title(tr("From"))
            // The whole address, which does not fit next to the title.
            .use_subtitle(true)
            .model(&gtk::StringList::new(&names))
            .selected(selected.unwrap_or(0) as u32)
            .build();
        fields.prepend(&from);
        let (st, svc) = (state.clone(), service.clone());
        let buffer = buffer.clone();
        let (sign, encrypt, method) = (sign.clone(), encrypt.clone(), method.clone());
        from.connect_selected_notify(move |row| {
            let Some((id, address)) = senders.get(row.selected() as usize) else { return };
            *sender.borrow_mut() = Some(address.email.clone());
            st.dirty.set(true);
            // Another address of the same account: the signature, the keys and the draft stay.
            let Some(a) = accounts.iter().find(|a| a.id == *id && *id != st.account.get()) else {
                return;
            };
            apply_crypto_defaults(&svc, a.id, &sign, &encrypt, &method);
            let old = st.account.replace(a.id);
            swap_signature(&buffer, &accounts, old, a);
            // The draft lives in the account's Drafts folder: it is moved to the new one.
            if let Some(id) = st.id.borrow_mut().take() {
                discard(&svc, old, id);
            }
        });
    }
    {
        let st = state.clone();
        buffer.connect_changed(move |_| st.dirty.set(true));
        let st = state.clone();
        later.receipt.connect_active_notify(move |_| st.dirty.set(true));
        for row in [&to, &cc, &bcc, &subject] {
            let st = state.clone();
            row.connect_changed(move |_| st.dirty.set(true));
        }
    }
    {
        // Adding or removing attachments changes the children of the FlowBox.
        let st = state.clone();
        let model = att_box.observe_children();
        model.connect_items_changed(move |_, _, _, _| st.dirty.set(true));
    }
    if let Some(q) = &quote {
        let (st, att_box, attached) = (state.clone(), att_box.clone(), attached.clone());
        q.connect(&editor, move |images| {
            attached.borrow_mut().extend(images);
            refresh_attachments(&att_box, &attached);
            st.dirty.set(true);
        });
    }
    let save: Rc<dyn Fn()> = {
        let (svc, st, collect, wt) =
            (service.clone(), state.clone(), collect.clone(), window_title.clone());
        Rc::new(move || {
            if !st.dirty.get() || st.saving.get() || st.sent.get() {
                return;
            }
            let Ok(out) = collect(false) else { return };
            st.dirty.set(false);
            st.saving.set(true);
            wt.set_subtitle(tr("Saving draft…"));
            let (svc, st, wt) = (svc.clone(), st.clone(), wt.clone());
            let id = st.id.borrow().clone();
            let svc2 = svc.clone();
            let account_id = st.account.get();
            // Quitting waits for it.
            let hold = crate::background::hold();
            glib::spawn_future_local(async move {
                let _hold = hold;
                let res = run_bg(async move {
                    svc.save_draft(account_id, &out, id.as_deref()).await.map_err(|e| e.to_string())
                })
                .await;
                st.saving.set(false);
                match res {
                    Ok(new_id) => {
                        let time = chrono::Local::now().format("%H:%M");
                        wt.set_subtitle(&trf!("Draft saved at {time}", time = time));
                        // If it was sent while being saved, the draft is redundant. Same if the
                        // sender was changed: it will be saved in the other account.
                        if st.sent.get() || st.account.get() != account_id {
                            discard(&svc2, account_id, new_id);
                        } else {
                            *st.id.borrow_mut() = Some(new_id);
                        }
                    }
                    Err(e) => {
                        st.dirty.set(true);
                        wt.set_subtitle(&trf!("Could not save the draft: {e}", e = e));
                    }
                }
            });
        })
    };
    let autosave = service.settings().compose.autosave_seconds;
    if autosave > 0 {
        let save = save.clone();
        let weak = dialog.downgrade();
        glib::timeout_add_seconds_local(autosave, move || {
            if weak.upgrade().is_none() {
                return glib::ControlFlow::Break;
            }
            save();
            glib::ControlFlow::Continue
        });
    }
    {
        let save = save.clone();
        dialog.connect_closed(move |_| save());
    }

    let (svc, d) = (service.clone(), dialog.clone());
    let st = state.clone();
    let (reminder, attach2) = (crate::attachment_reminder::Reminder::default(), attach.clone());
    send.connect_clicked(move |btn| {
        let out = match collect(true).and_then(|o| o.validate().map(|_| o)) {
            Ok(o) => o,
            Err(e) => {
                error.set_label(&e.to_string());
                error.set_visible(true);
                return;
            }
        };
        let send_at = later.send_at();
        let follow_up_days = later.follow_up_days();
        if send_at.is_some_and(|t| t <= chrono::Utc::now()) {
            error.set_label(tr("The sending time has already passed"));
            error.set_visible(true);
            return;
        }
        if !reminder.check(&svc, &out, btn, &attach2) {
            return;
        }
        let label = btn.label().map(|l| l.to_string()).unwrap_or_default();
        btn.set_sensitive(false);
        btn.set_label(if send_at.is_some() { tr("Scheduling…") } else { tr("Sending…") });
        let (svc, d, btn, error, on_sent, st) =
            (svc.clone(), d.clone(), btn.clone(), error.clone(), on_sent.clone(), st.clone());
        let svc2 = svc.clone();
        let parent = parent_widget.clone();
        let account_id = st.account.get();
        glib::spawn_future_local(async move {
            let out2 = out.clone();
            let res = run_bg(async move {
                match send_at {
                    Some(at) => {
                        let new = rustlook_core::NewScheduled {
                            send_at: at,
                            message: out2,
                            follow_up_days,
                        };
                        svc.schedule_message(account_id, &new).await.map(|s| (Some(s), None))
                    }
                    None => svc.send_or_delay(account_id, &out2, follow_up_days).await,
                }
                .map_err(|e| e.to_string())
            })
            .await;
            match res {
                Ok((scheduled, report)) => {
                    st.sent.set(true);
                    if let Some(id) = st.id.borrow_mut().take() {
                        discard(&svc2, account_id, id);
                    }
                    d.close();
                    let toast = match (scheduled, report) {
                        // Scheduled for later.
                        (Some(s), _) if send_at.is_some() => adw::Toast::builder()
                            .title(trf!("Will be sent {}", crate::send_later::when(s.send_at)))
                            .button_label(tr("View"))
                            .action_name("app.scheduled")
                            .build(),
                        // Held back a few seconds so it can be undone.
                        (Some(s), _) => {
                            let secs = svc2.settings().send_later.undo_seconds;
                            crate::send_later::run_after(&svc2, secs);
                            let t = adw::Toast::builder()
                                .title(tr("Sending…"))
                                .button_label(tr("Undo"))
                                .timeout(secs.max(1))
                                .build();
                            let (svc, parent) = (svc2.clone(), parent.clone());
                            t.connect_button_clicked(move |_| match svc.cancel_scheduled(s.id) {
                                Ok(msg) => present_dyn(
                                    &parent,
                                    &svc,
                                    s.account_id,
                                    msg,
                                    None,
                                    Rc::new(|_| {}),
                                ),
                                Err(e) => {
                                    tracing::warn!(error = %e, "could not undo the send")
                                }
                            });
                            t
                        }
                        (None, Some(r)) if r.saved_to_sent => adw::Toast::new(tr("Message sent")),
                        _ => adw::Toast::new(tr("Message sent (could not be saved in Sent)")),
                    };
                    on_sent(toast);
                }
                Err(e) => {
                    error.set_label(&trf!("Could not send: {e}", e = e));
                    error.set_visible(true);
                    btn.set_sensitive(true);
                    btn.set_label(&label);
                }
            }
        });
    });

    {
        let (send, attach) = (send.downgrade(), attach.downgrade());
        shortcuts::on_compose(&dialog, move |command| {
            let button = match command {
                Command::Send => send.upgrade(),
                Command::Attach => attach.upgrade(),
                _ => return editor.run(command),
            };
            button.is_some_and(|b| shortcuts::press(&b))
        });
    }
    dialog.present(Some(parent));
}

struct DraftState {
    id: RefCell<Option<String>>,
    /// Sender account (can be changed in "From" if there are several).
    account: Cell<i64>,
    dirty: Cell<bool>,
    saving: Cell<bool>,
    sent: Cell<bool>,
}

/// Deletes the draft in the background; if it fails, it just stays in Drafts.
fn discard(svc: &Arc<Service>, account_id: i64, id: String) {
    let svc = svc.clone();
    glib::spawn_future_local(async move {
        let _ =
            run_bg(
                async move { svc.discard_draft(account_id, &id).await.map_err(|e| e.to_string()) },
            )
            .await;
    });
}

/// Signature block with the standard "-- " separator.
fn signature_block(sig: &str) -> String {
    format!("\n\n-- \n{sig}")
}

/// On changing sender, swaps the previous account's signature for the new one.
fn swap_signature(
    buffer: &gtk::TextBuffer,
    accounts: &[rustlook_core::Account],
    old: i64,
    new: &rustlook_core::Account,
) {
    let old_sig = accounts.iter().find(|a| a.id == old).and_then(|a| a.signature.as_deref());
    let Some(old_sig) = old_sig else { return };
    let new_block = new.signature.as_deref().map(signature_block).unwrap_or_default();
    Editor::replace_first(buffer, &signature_block(old_sig), &new_block);
}

/// List of templates: clicking one inserts it; also save the current one.
fn templates_menu(
    popover: &gtk::Popover,
    service: &Arc<Service>,
    subject: &adw::EntryRow,
    buffer: &gtk::TextBuffer,
    signature: Option<&str>,
) -> gtk::Box {
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .width_request(280)
        .build();
    let list = gtk::ListBox::builder().css_classes(["navigation-sidebar"]).build();
    let templates = service.store().templates().unwrap_or_default();
    if templates.is_empty() {
        content.append(
            &gtk::Label::builder()
                .label(tr("No templates yet"))
                .css_classes(["dim-label"])
                .margin_top(6)
                .build(),
        );
    }
    for t in &templates {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        row.append(&gtk::Image::from_icon_name("text-x-generic-symbolic"));
        row.append(
            &gtk::Label::builder()
                .label(&t.name)
                .xalign(0.0)
                .hexpand(true)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .build(),
        );
        let delete = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text(tr("Delete template"))
            .css_classes(["flat", "circular"])
            .build();
        let (svc, p, id) = (service.clone(), popover.clone(), t.id);
        delete.connect_clicked(move |_| {
            let _ = svc.store().delete_template(id);
            p.popdown();
        });
        row.append(&delete);
        list.append(&row);
    }
    {
        let (p, subject, buffer) = (popover.clone(), subject.clone(), buffer.clone());
        list.connect_row_activated(move |_, row| {
            let Some(t) = templates.get(row.index() as usize) else { return };
            if subject.text().is_empty() {
                subject.set_text(&t.subject);
            }
            buffer.insert_at_cursor(&t.body);
            p.popdown();
        });
    }
    content.append(&list);
    content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    let name = gtk::Entry::builder().placeholder_text(tr("Template name")).build();
    let save = gtk::Button::builder()
        .child(&crate::icons::content(
            "document-save-symbolic",
            tr("Save this message as a template"),
        ))
        .build();
    {
        let (svc, p, subject, buffer, name) =
            (service.clone(), popover.clone(), subject.clone(), buffer.clone(), name.clone());
        let sig = signature.map(signature_block);
        save.connect_clicked(move |_| {
            let mut body = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).to_string();
            if let Some(sig) = &sig {
                body = body.replacen(sig, "", 1);
            }
            match svc.store().save_template(&name.text(), &subject.text(), body.trim_end()) {
                Ok(_) => p.popdown(),
                Err(e) => name.set_placeholder_text(Some(&e.to_string())),
            }
        });
    }
    content.append(&name);
    content.append(&save);
    content
}

/// Sets the sign and encrypt buttons as the account says. Without an own key for its system
/// they are disabled.
fn apply_crypto_defaults(
    service: &Arc<Service>,
    account_id: i64,
    sign: &gtk::ToggleButton,
    encrypt: &gtk::ToggleButton,
    method: &Cell<rustlook_core::CryptoMethod>,
) {
    use rustlook_core::CryptoMethod;
    let c = service.store().account_crypto(account_id).unwrap_or_default();
    let has_key = match c.method {
        CryptoMethod::Pgp => c.pgp_key_id.is_some(),
        CryptoMethod::Smime => c.smime_key_id.is_some(),
    };
    let name = match c.method {
        CryptoMethod::Pgp => "OpenPGP",
        CryptoMethod::Smime => "S/MIME",
    };
    method.set(c.method);
    sign.set_active(has_key && c.sign_by_default);
    encrypt.set_active(has_key && c.encrypt_by_default);
    sign.set_sensitive(has_key);
    encrypt.set_sensitive(has_key);
    let (st, et) = if has_key {
        (trf!("Sign ({name})", name = name), trf!("Encrypt ({name})", name = name))
    } else {
        let hint = tr("Create or choose a key in Preferences → Encryption");
        (trf!("Sign: {hint}", hint = hint), trf!("Encrypt: {hint}", hint = hint))
    };
    sign.set_tooltip_text(Some(&st));
    encrypt.set_tooltip_text(Some(&et));
}
