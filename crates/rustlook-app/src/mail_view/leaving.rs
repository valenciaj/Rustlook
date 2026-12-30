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
use rustlook_core::config::AfterRemoving;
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

/// Positions of the other rows, starting with the one to open when the one at `from` goes.
fn neighbours(rows: usize, from: usize, after: AfterRemoving) -> Vec<usize> {
    let (below, above) = (from + 1..rows, (0..from).rev());
    match after {
        AfterRemoving::Next => below.chain(above).collect(),
        AfterRemoving::Previous => above.chain(below).collect(),
        AfterRemoving::Nothing => Vec::new(),
    }
}

impl MailView {
    /// The messages that can be opened once these are gone, the best one first. None if the open
    /// message stays.
    pub(super) fn messages_after(&self, gone: &[i64]) -> Vec<i64> {
        let after = self.service.settings().reading.after_removing;
        let open = self.current_message.borrow().as_ref().map(|(m, _)| m.id);
        let Some(open) = open.filter(|id| gone.contains(id)) else { return Vec::new() };
        // Opening a draft is editing it.
        if after == AfterRemoving::Nothing || self.in_drafts() {
            return Vec::new();
        }
        // The list may no longer be the one the message was opened from.
        let Some(from) = self.position_of(open) else { return Vec::new() };
        let (messages, threads) = (self.message_rows.borrow(), self.thread_rows.borrow());
        let left = |m: &&MessageSummary| !gone.contains(&m.id) && !self.leaving.is_leaving(m);
        let is_child = |i: usize| {
            let row = self.messages.row_at_index(i as i32);
            row.is_some_and(|r| r.has_css_class("thread-child"))
        };
        let last_left = |i: usize| threads[i].messages.iter().rev().find(left).map(|m| m.id);
        // The rest of a collapsed conversation keeps its row.
        if let Some(id) = last_left(from).filter(|_| !is_child(from)) {
            return vec![id];
        }
        // The row of its own expanded conversation is not another message.
        let own = (0..from).rev().find(|i| !is_child(*i)).filter(|_| is_child(from));
        let target = |i: usize| match is_child(i) {
            true => messages.get(i).filter(left).map(|m| m.id),
            false => last_left(i).filter(|_| Some(i) != own),
        };
        neighbours(messages.len(), from, after).into_iter().filter_map(target).collect()
    }

    /// Row of the message: in an expanded conversation, its own; in a collapsed one, that of the
    /// conversation.
    fn position_of(&self, id: i64) -> Option<usize> {
        let (messages, threads) = (self.message_rows.borrow(), self.thread_rows.borrow());
        let own = messages.iter().rposition(|m| m.id == id);
        own.or_else(|| threads.iter().position(|t| t.messages.iter().any(|m| m.id == id)))
    }

    /// Opens the first of these messages that has a row, as a click would. Those of other folders
    /// lose theirs when a single message is left of their conversation here.
    pub(super) fn open_listed(&self, ids: &[i64]) {
        // With several selected, opening one would forget the others.
        if self.selection.active() {
            return;
        }
        let at = ids.iter().find_map(|id| self.position_of(*id));
        let Some(row) = at.and_then(|i| self.messages.row_at_index(i as i32)) else { return };
        row.grab_focus();
        self.messages.emit_by_name::<()>("row-activated", &[&row]);
    }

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
        let next = self.messages_after(ids);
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
        self.open_listed(&next);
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
            let (rows, threads) = (self.message_rows.borrow(), self.thread_rows.borrow());
            // An expanded conversation also has rows for messages of other folders.
            let has = |i: &usize| {
                let own = rows.get(*i).into_iter();
                own.chain(&threads[*i].messages).any(|m| messages.contains(&key(m)))
            };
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_neighbour_is_the_next_one_or_the_previous_one_at_the_end() {
        use AfterRemoving::{Next, Nothing, Previous};
        assert_eq!(neighbours(4, 1, Next), [2, 3, 0]);
        assert_eq!(neighbours(3, 2, Next), [1, 0]);
        assert_eq!(neighbours(4, 2, Previous), [1, 0, 3]);
        assert_eq!(neighbours(3, 0, Previous), [1, 2]);
        assert!(neighbours(3, 1, Nothing).is_empty());
        assert!(neighbours(1, 0, Next).is_empty());
    }
}
