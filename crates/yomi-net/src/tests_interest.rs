use alloc::vec;

use yomi_id::{EntityKey, EntityKind};

use crate::{InterestConfig, InterestOut, InterestSet};

fn key(kind: u16, local: u64) -> EntityKey {
    EntityKey {
        kind: EntityKind(kind),
        local_raw: local,
    }
}

fn ready(set: &mut InterestSet, out: &mut InterestOut) {
    set.set_session_live(true, 0, out);
    set.set_online(true, 0, out);
}

#[test]
fn new_view_keys_subscribe_and_removed_keys_stop_renewing() {
    let mut set = InterestSet::new(InterestConfig::DEFAULT);
    set.declare_kind(1, 1_000).unwrap();
    let mut out = InterestOut::new();
    ready(&mut set, &mut out);
    set.set_view(1, &[key(1, 7), key(1, 8)], 0, &mut out)
        .unwrap();
    assert_eq!(out.subscribe.len(), 1);
    assert_eq!(out.subscribe[0].keys, vec![key(1, 7), key(1, 8)]);
    let first = out.subscribe[0].clone();
    out.clear();
    set.on_reply(first.req_id, first.cancel_gen, true, 0, 0, &mut out);
    assert!(out.subscribe.is_empty());
    assert_eq!(set.next_due_ms(), Some(800));
    set.set_view(1, &[key(1, 7)], 10, &mut out).unwrap();
    assert!(out.subscribe.is_empty());
    set.tick(800, 0, &mut out);
    assert_eq!(out.subscribe.len(), 1);
    assert_eq!(out.subscribe[0].keys, vec![key(1, 7)]);
}

#[test]
fn removed_inflight_key_does_not_return() {
    let mut set = InterestSet::new(InterestConfig::DEFAULT);
    set.declare_kind(2, 5_000).unwrap();
    let mut out = InterestOut::new();
    ready(&mut set, &mut out);
    set.set_view(2, &[key(2, 1), key(2, 2)], 0, &mut out)
        .unwrap();
    let batch = out.subscribe[0].clone();
    set.set_view(2, &[key(2, 1)], 1, &mut out).unwrap();
    out.clear();
    set.on_reply(batch.req_id, batch.cancel_gen, true, 1, 0, &mut out);
    set.tick(10_000, 0, &mut out);
    assert_eq!(out.subscribe[0].keys, vec![key(2, 1)]);
}

#[test]
fn hidden_pauses_and_resume_renews_due_keys() {
    let mut set = InterestSet::new(InterestConfig::DEFAULT);
    set.declare_kind(3, 1_000).unwrap();
    let mut out = InterestOut::new();
    ready(&mut set, &mut out);
    set.set_view(3, &[key(3, 4)], 0, &mut out).unwrap();
    let cancel_gen = out.subscribe[0].cancel_gen;
    out.clear();
    set.set_visible(false, 1, &mut out);
    assert_eq!(out.abort[0].cancel_gen, cancel_gen);
    assert!(set.next_due_ms().is_none());
    set.tick(5_000, 0, &mut out);
    assert!(out.subscribe.is_empty());
    out.clear();
    set.set_visible(true, 5_000, &mut out);
    assert_eq!(out.subscribe.len(), 1);
}

#[test]
fn kind_and_key_caps_return_full() {
    let mut set = InterestSet::new(InterestConfig {
        max_kinds: 1,
        max_keys: 1,
        ..InterestConfig::DEFAULT
    });
    set.declare_kind(1, 100).unwrap();
    assert_eq!(set.declare_kind(2, 100), Err(crate::InterestError::Full));
    let mut out = InterestOut::new();
    ready(&mut set, &mut out);
    set.set_view(1, &[key(1, 1)], 0, &mut out).unwrap();
    assert_eq!(
        set.set_view(1, &[key(1, 1), key(1, 2)], 0, &mut out),
        Err(crate::InterestError::Full)
    );
}

#[test]
fn reset_session_clears_keys_and_aborts() {
    let mut set = InterestSet::new(InterestConfig::DEFAULT);
    set.declare_kind(1, 100).unwrap();
    let mut out = InterestOut::new();
    ready(&mut set, &mut out);
    set.set_view(1, &[key(1, 9)], 0, &mut out).unwrap();
    out.clear();
    set.reset_session(&mut out);
    assert_eq!(out.abort.len(), 1);
    assert!(set.next_due_ms().is_none());
    set.set_session_live(true, 1, &mut out);
    assert!(out.subscribe.is_empty());
}

#[test]
fn empty_set_has_no_idle_timer() {
    let set = InterestSet::new(InterestConfig::DEFAULT);
    assert!(set.next_due_ms().is_none());
}

#[test]
fn failure_backs_off_and_does_not_retry_immediately() {
    let mut set = InterestSet::new(InterestConfig::DEFAULT);
    set.declare_kind(1, 1_000).unwrap();
    let mut out = InterestOut::new();
    ready(&mut set, &mut out);
    set.set_view(1, &[key(1, 1)], 0, &mut out).unwrap();
    let batch = out.subscribe[0].clone();
    out.clear();
    set.on_reply(batch.req_id, batch.cancel_gen, false, 0, 0, &mut out);
    assert!(out.subscribe.is_empty());
    assert_eq!(set.next_due_ms(), Some(1_000));
    set.tick(999, 0, &mut out);
    assert!(out.subscribe.is_empty());
    set.tick(1_000, 0, &mut out);
    assert_eq!(out.subscribe.len(), 1);
}
