// SPDX-License-Identifier: GPL-3.0-or-later
//! Notices from the server (RFC 8620, 7.3): a connection that stays open and sends a line for
//! each change.

use crate::Result;
use std::time::Duration;
use tokio::time::Instant;

/// How often the server is asked to give signs of life.
pub(super) const PING: Duration = Duration::from_secs(60);
/// Without any for this long, the connection is dead. Servers may choose a longer interval.
const SILENCE: Duration = Duration::from_secs(6 * 60);
/// Longest line that is kept; no notice is that long.
const MAX_LINE: usize = 64 * 1024;

pub struct Events {
    response: reqwest::Response,
    lines: Lines,
    heard: Instant,
}

impl Events {
    pub(super) fn new(response: reqwest::Response) -> Self {
        Self { response, lines: Lines::default(), heard: Instant::now() }
    }

    /// Waits until something changes: `true`. `false` if the server has closed the connection.
    /// It can be cancelled and called again.
    pub async fn changed(&mut self) -> Result<bool> {
        loop {
            let Some(chunk) = self.response.chunk().await? else { return Ok(false) };
            self.heard = Instant::now();
            if self.lines.push(&chunk) {
                return Ok(true);
            }
        }
    }

    pub fn is_dead(&self) -> bool {
        self.heard.elapsed() > SILENCE
    }
}

#[derive(Default)]
struct Lines {
    partial: Vec<u8>,
}

impl Lines {
    /// Adds what has arrived. Does it complete the notice of a change?
    fn push(&mut self, chunk: &[u8]) -> bool {
        let mut changed = false;
        for b in chunk {
            if matches!(b, b'\n' | b'\r') {
                changed |= is_change(&self.partial);
                self.partial.clear();
            } else if self.partial.len() < MAX_LINE {
                self.partial.push(*b);
            }
        }
        changed
    }
}

fn is_change(line: &[u8]) -> bool {
    let Some(data) = line.strip_prefix(b"data:") else { return false };
    serde_json::from_slice::<serde_json::Value>(data).is_ok_and(|v| v["@type"] == "StateChange")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notices() {
        let mut l = Lines::default();
        assert!(!l.push(b": hello\r\n\r\nevent: ping\ndata: {\"interval\":60}\n\n"));
        assert!(!l.push(b"event: state\ndata: {\"@type\":\"State"));
        assert!(l.push(b"Change\",\"changed\":{}}\n\n"));
        assert!(!l.push(b"\n"));
    }
}
