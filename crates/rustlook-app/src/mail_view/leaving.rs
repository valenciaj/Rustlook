// SPDX-License-Identifier: GPL-3.0-or-later
//! Actions that take messages out of the list (delete, archive, move, spam). The messages
//! disappear right away and the server is told in the background, which can take seconds; if that
//! fails, they come back.

use super::MailView;
use super::selection::done_text;
use crate::run_bg;
use adw::prelude::*;
use gtk::glib;
use rustlook_core::MessageSummary;
use rustlook_service::Service;
use rustlook_service::bulk::BulkAction;
use std::cell::{Cell, RefCell};
use std::collections::{HashSet, VecDeque};
use std::rc::Rc;

/// A message: id, folder and UID. The id is not enough, because the database gives that of a
/// deleted message to a new one.
type Key = (i64, i64, u32);

fn key(m: &MessageSummary) -> Key {
    (m.id, m.folder_id, m.uid)
}

/// The database still has this same message.
fn is_here(service: &Service, k: &Key) -> bool {
    service.store().message(k.0).is_ok_and(|m| key(&m) == *k)
}

struct Batch {
    messages: Vec<Key>,
    action: BulkAction,
}

#[derive(Default)]
pub(super) struct Leaving {
    /// Hidden from the list while the server is told.
    messages: RefCell<HashSet<Key>>,
    /// What the server has not been told yet. One batch at a time: each one opens a connection,
    /// and servers limit how many there can be.
    queue: RefCell<VecDeque<Batch>>,
    working: Cell<bool>,
}

impl Leaving {
    /// How many messages are hidden, at most, from a list.
    pub(super) fn len(&self) -> usize {
        self.messages.borrow().len()
    }

    pub(super) fn is_leaving(&self, m: &MessageSummary) -> bool {
        self.messages.borrow().contains(&key(m))
    }

    /// The next batch, together with those that follow it with the same action.
    fn next(&self) -> Option<Batch> {
        let mut queue = self.queue.borrow_mut();
        let mut batch = queue.pop_front()?;
        while let Some(more) = queue.pop_front_if(|b| b.action == batch.action) {
            batch.messages.extend(more.messages);
        }
        Some(batch)
    }
}

/// Does the action take the messages out of the list?
pub(super) fn takes_away(action: BulkAction) -> bool {
    matches!(
        action,
        BulkAction::Archive
            | BulkAction::Delete
            | BulkAction::Spam
            | BulkAction::NotSpam
            | BulkAction::Move { .. }
    )
}

impl MailView {
    /// Hides the messages and leaves the action for the background.
    pub(super) fn take_away(self: &Rc<Self>, ids: &[i64], action: BulkAction) {
        let messages: Vec<Key> = {
            let store = self.service.store();
            let found = ids.iter().filter_map(|id| store.message(*id).ok());
            // Those already leaving stay with their first action.
            found.filter(|m| !self.leaving.is_leaving(m)).map(|m| key(&m)).collect()
        };
        self.leaving.messages.borrow_mut().extend(&messages);
        // Dragging a message that is not selected leaves the selection as it was.
        let selected = self.selected_messages().iter().all(|m| ids.contains(&m.id));
        let open = self.current_message.borrow().as_ref().map(|(m, _)| m.id);
        if open.is_some_and(|id| ids.contains(&id)) {
            self.clear_reader();
        }
        if !self.remove_rows(&messages) {
            self.load_messages();
        }
        if selected {
            self.unselect();
        }
        if messages.is_empty() {
            return;
        }
        self.leaving.queue.borrow_mut().push_back(Batch { messages, action });
        if !self.leaving.working.replace(true) {
            glib::spawn_future_local(self.clone().tell_server());
        }
    }

    /// Takes only these messages out of the list, which is much faster than building it again.
    /// `false`, without touching anything, if there is more to change than whole rows.
    fn remove_rows(&self, messages: &[Key]) -> bool {
        let gone: Vec<usize> = {
            let threads = self.thread_rows.borrow();
            let has = |i: &usize| threads[*i].messages.iter().any(|m| messages.contains(&key(m)));
            let gone: Vec<usize> = (0..threads.len()).filter(has).collect();
            let alone = |i: &usize| {
                let next = self.messages.row_at_index(*i as i32 + 1);
                // The rows of an expanded conversation follow its own.
                threads[*i].messages.len() == 1
                    && !next.is_some_and(|r| r.has_css_class("thread-child"))
            };
            // An empty list may have more messages to show.
            if gone.len() == threads.len() || !gone.iter().all(alone) {
                return false;
            }
            gone
        };
        let focused = self.take_focus();
        self.change_selection(|| {
            for i in gone.into_iter().rev() {
                if let Some(row) = self.messages.row_at_index(i as i32) {
                    self.messages.remove(&row);
                }
                self.message_rows.borrow_mut().remove(i);
                self.thread_rows.borrow_mut().remove(i);
            }
        });
        if let Some(at) = focused {
            self.focus_row(at);
        }
        true
    }

    async fn tell_server(self: Rc<Self>) {
        // Quitting waits for this: the user has already seen the messages go.
        let _hold = crate::background::hold();
        self.work_started();
        while let Some(Batch { messages, action }) = self.leaving.next() {
            let (svc, sent) = (self.service.clone(), messages.clone());
            let result = run_bg(async move {
                // While they waited, a sync may have given the id to another message. Those that
                // are simply gone are sent, to be counted as failed.
                let ids: Vec<i64> = sent
                    .iter()
                    .filter(|k| is_here(&svc, k) || svc.store().message(k.0).is_err())
                    .map(|k| k.0)
                    .collect();
                svc.bulk(&ids, action).await.map_err(|e| e.to_string())
            })
            .await;
            {
                let mut leaving = self.leaving.messages.borrow_mut();
                for k in &messages {
                    leaving.remove(k);
                }
            }
            // The list already looks as it should unless something could not go.
            if messages.iter().any(|k| is_here(&self.service, k)) {
                self.load_messages();
            }
            self.refresh_folder_counts();
            let (text, seconds) = match result {
                Ok(r) if r.failed > 0 && messages.len() == 1 => (Some(r.errors.join("; ")), 8),
                Ok(r) if r.failed > 0 => (r.failure(), 8),
                Ok(r) => (done_text(action, r.done).filter(|_| r.done > 0), 5),
                Err(e) => (Some(e), 8),
            };
            if let Some(text) = text {
                let toast = adw::Toast::builder().title(text).timeout(seconds).build();
                self.toasts.add_toast(toast);
            }
        }
        self.work_ended();
        self.leaving.working.set(false);
    }
}
