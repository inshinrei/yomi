use crate::window::{Hot, ListWindow};

pub(crate) struct UndoRow {
    local: u64,
    hot: Option<Hot>,
    cold: Vec<u8>,
}

pub(crate) fn begin(window: &mut ListWindow) {
    window.undo.clear();
    window.saved_follow = window.follow_latest;
    window.saved_limit = window.latest_limit;
    window.saved_lo = window.latest_lo;
    window.saved_gap = window.gap;
    window.saved_edge = window.edge;
    window.undo_active = true;
}

pub(crate) fn commit(window: &mut ListWindow) {
    window.undo_active = false;
    window.undo.clear();
}

pub(crate) fn rollback(window: &mut ListWindow) {
    window.undo_active = false;
    while let Some(row) = window.undo.pop() {
        if window.table.get_hot(&row.local).is_some() {
            let _ = window.table.remove(&row.local);
        }
        if let Some(hot) = row.hot {
            let inserted = window.table.insert(row.local, hot, row.cold);
            debug_assert!(inserted.is_ok());
        }
    }
    window.follow_latest = window.saved_follow;
    window.latest_limit = window.saved_limit;
    window.latest_lo = window.saved_lo;
    window.gap = window.saved_gap;
    window.edge = window.saved_edge;
}

pub(crate) fn note(window: &mut ListWindow, local: u64) {
    if !window.undo_active || window.undo.iter().any(|row| row.local == local) {
        return;
    }
    let hot = window.table.get_hot(&local).copied();
    let cold = window
        .table
        .get_cold_mut(&local)
        .map(core::mem::take)
        .unwrap_or_default();
    debug_assert!(window.undo.len() < window.undo.capacity());
    window.undo.push(UndoRow { local, hot, cold });
}
