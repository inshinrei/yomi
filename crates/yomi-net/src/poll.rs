use alloc::vec::Vec;

use compact_str::CompactString;
use yomi_storage::{StorageError, StorageTx};

use crate::types::{HttpRequestEffect, NetAbort};

/// Already-split poll response. Parsing stays with the caller.
/// `next_url` of `None` keeps the current cursor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PollSplit {
    pub next_url: Option<CompactString>,
    pub events: Vec<Vec<u8>>,
    pub fetch_timeout_ms: u32,
    pub next_delay_ms: u32,
}

/// Host-visible poll output.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PollOut {
    pub send: Vec<HttpRequestEffect>,
    pub abort: Vec<NetAbort>,
}

impl PollOut {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.send.clear();
        self.abort.clear();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PollError {
    Url,
    Busy,
    Split,
}

/// One borrowed commit batch. The cursor is written through [`Self::write_cursor`].
///
/// The commit closure must call [`Self::write_cursor`] inside the same
/// transaction that applies [`Self::events`].
pub struct PollBatch<'a> {
    pub(crate) events: &'a [Vec<u8>],
    pub(crate) cursor: Option<&'a str>,
}

impl PollBatch<'_> {
    pub fn events(&self) -> &[Vec<u8>] {
        self.events
    }

    pub fn cursor(&self) -> Option<&str> {
        self.cursor
    }

    pub fn write_cursor(&self, tx: &mut dyn StorageTx) -> Result<(), StorageError> {
        if let Some(url) = self.cursor {
            tx.put_poll_url(url)?;
        }
        Ok(())
    }
}
