use alloc::vec;

use yomi_id::{EntityKey, EntityKind};

use crate::{InterestConfig, InterestOut, InterestSet, InterestTtl};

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

fn renew(ttl_ms: u32) -> InterestTtl {
    InterestTtl::Renew { ttl_ms }
}

#[test]
fn new_view_keys_subscribe_and_removed_keys_stop_renewing() {
    let mut set = InterestSet::new(InterestConfig::DEFAULT);
    set.declare_kind(1, renew(1_000)).unwrap();
    let mut out = InterestOut::new();
    ready(&mut set, &mut out);
    set.set_view(1, &[key(9, 7), key(9, 8)], 0, &mut out)
        .unwrap();
    assert_eq!(out.subscribe.len(), 1);
    assert_eq!(out.subscribe[0].keys, vec![key(9, 7), key(9, 8)]);
    let first = out.subscribe[0].clone();
    out.clear();
    set.on_reply(first.req_id, first.cancel_gen, true, 0, &mut out);
    assert!(out.subscribe.is_empty());
    assert_eq!(set.next_due_ms(), Some(800));
    set.set_view(1, &[key(9, 7)], 10, &mut out).unwrap();
    assert!(out.subscribe.is_empty());
    set.tick(800, &mut out);
    assert_eq!(out.subscribe.len(), 1);
    assert_eq!(out.subscribe[0].keys, vec![key(9, 7)]);
}

#[test]
fn two_interest_kinds_share_the_same_entity() {
    let mut set = InterestSet::new(InterestConfig::DEFAULT);
    set.declare_kind(1, renew(1_000)).unwrap();
    set.declare_kind(2, renew(1_000)).unwrap();
    let mut out = InterestOut::new();
    ready(&mut set, &mut out);
    let user = key(9, 7);
    set.set_view(1, &[user], 0, &mut out).unwrap();
    set.set_view(2, &[user], 0, &mut out).unwrap();
    assert_eq!(out.subscribe.len(), 2);
    assert_eq!(out.subscribe[0].kind, 1);
    assert_eq!(out.subscribe[1].kind, 2);
    assert_eq!(out.subscribe[0].keys, vec![user]);
    assert_eq!(out.subscribe[1].keys, vec![user]);
}

#[test]
fn removed_inflight_key_does_not_return() {
    let mut set = InterestSet::new(InterestConfig::DEFAULT);
    set.declare_kind(2, renew(5_000)).unwrap();
    let mut out = InterestOut::new();
    ready(&mut set, &mut out);
    set.set_view(2, &[key(2, 1), key(2, 2)], 0, &mut out)
        .unwrap();
    let batch = out.subscribe[0].clone();
    set.set_view(2, &[key(2, 1)], 1, &mut out).unwrap();
    out.clear();
    set.on_reply(batch.req_id, batch.cancel_gen, true, 1, &mut out);
    set.tick(10_000, &mut out);
    assert_eq!(out.subscribe[0].keys, vec![key(2, 1)]);
}

#[test]
fn emptying_a_kind_aborts_inflight_and_clears_retry() {
    let mut set = InterestSet::new(InterestConfig::DEFAULT);
    set.declare_kind(1, renew(1_000)).unwrap();
    let mut out = InterestOut::new();
    ready(&mut set, &mut out);
    set.set_view(1, &[key(1, 1)], 0, &mut out).unwrap();
    let cancel_gen = out.subscribe[0].cancel_gen;
    out.clear();
    set.set_view(1, &[], 1, &mut out).unwrap();
    assert_eq!(out.abort[0].cancel_gen, cancel_gen);
    assert!(set.next_due_ms().is_none());
    set.tick(60_000, &mut out);
    assert!(out.subscribe.is_empty());
}

#[test]
fn hidden_pauses_and_resume_renews_due_keys() {
    let mut set = InterestSet::new(InterestConfig::DEFAULT);
    set.declare_kind(3, renew(1_000)).unwrap();
    let mut out = InterestOut::new();
    ready(&mut set, &mut out);
    set.set_view(3, &[key(3, 4)], 0, &mut out).unwrap();
    let cancel_gen = out.subscribe[0].cancel_gen;
    out.clear();
    set.set_visible(false, 1, &mut out);
    assert_eq!(out.abort[0].cancel_gen, cancel_gen);
    assert!(set.next_due_ms().is_none());
    set.tick(5_000, &mut out);
    assert!(out.subscribe.is_empty());
    out.clear();
    set.set_visible(true, 5_000, &mut out);
    assert_eq!(out.subscribe.len(), 1);
}

#[test]
fn kind_and_key_caps_count_distinct_keys() {
    let mut set = InterestSet::new(InterestConfig {
        max_kinds: 1,
        max_keys: 1,
        ..InterestConfig::DEFAULT
    });
    set.declare_kind(1, renew(1_000)).unwrap();
    assert_eq!(
        set.declare_kind(2, renew(1_000)),
        Err(crate::InterestError::Full)
    );
    let mut out = InterestOut::new();
    ready(&mut set, &mut out);
    set.set_view(1, &[key(1, 1), key(1, 1)], 0, &mut out)
        .unwrap();
    assert_eq!(
        set.set_view(1, &[key(1, 1), key(1, 2)], 0, &mut out),
        Err(crate::InterestError::Full)
    );
}

#[test]
fn reset_session_clears_keys_and_aborts() {
    let mut set = InterestSet::new(InterestConfig::DEFAULT);
    set.declare_kind(1, renew(1_000)).unwrap();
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
    set.declare_kind(1, renew(1_000)).unwrap();
    let mut out = InterestOut::new();
    ready(&mut set, &mut out);
    set.set_view(1, &[key(1, 1)], 0, &mut out).unwrap();
    let batch = out.subscribe[0].clone();
    out.clear();
    set.on_reply(batch.req_id, batch.cancel_gen, false, 0, &mut out);
    assert!(out.subscribe.is_empty());
    assert_eq!(set.next_due_ms(), Some(1_000));
    set.tick(999, &mut out);
    assert!(out.subscribe.is_empty());
    set.tick(1_000, &mut out);
    assert_eq!(out.subscribe.len(), 1);
}

#[test]
fn deadline_abort_retries_after_backoff() {
    let mut set = InterestSet::new(InterestConfig {
        timeout_ms: 50,
        ..InterestConfig::DEFAULT
    });
    set.declare_kind(1, renew(1_000)).unwrap();
    let mut out = InterestOut::new();
    ready(&mut set, &mut out);
    set.set_view(1, &[key(1, 1)], 0, &mut out).unwrap();
    let cancel_gen = out.subscribe[0].cancel_gen;
    out.clear();
    set.tick(50, &mut out);
    assert_eq!(out.abort[0].cancel_gen, cancel_gen);
    assert!(out.subscribe.is_empty());
    assert_eq!(set.next_due_ms(), Some(1_050));
}

#[test]
fn stale_reply_after_abort_is_dropped() {
    let mut set = InterestSet::new(InterestConfig::DEFAULT);
    set.declare_kind(1, renew(1_000)).unwrap();
    let mut out = InterestOut::new();
    ready(&mut set, &mut out);
    set.set_view(1, &[key(1, 1)], 0, &mut out).unwrap();
    let batch = out.subscribe[0].clone();
    out.clear();
    set.set_visible(false, 1, &mut out);
    set.set_visible(true, 2, &mut out);
    let live = out.subscribe[0].clone();
    out.clear();
    set.on_reply(batch.req_id, batch.cancel_gen, true, 3, &mut out);
    assert!(out.subscribe.is_empty());
    set.on_reply(live.req_id, live.cancel_gen, true, 3, &mut out);
    assert_eq!(set.next_due_ms(), Some(803));
}

#[test]
fn batching_sends_remaining_keys_after_the_first_reply() {
    let mut set = InterestSet::new(InterestConfig {
        batch_keys: 1,
        ..InterestConfig::DEFAULT
    });
    set.declare_kind(1, renew(1_000)).unwrap();
    let mut out = InterestOut::new();
    ready(&mut set, &mut out);
    set.set_view(1, &[key(1, 1), key(1, 2)], 0, &mut out)
        .unwrap();
    assert_eq!(out.subscribe[0].keys, vec![key(1, 1)]);
    let first = out.subscribe[0].clone();
    out.clear();
    set.on_reply(first.req_id, first.cancel_gen, true, 0, &mut out);
    assert_eq!(out.subscribe[0].keys, vec![key(1, 2)]);
}

#[test]
fn one_shot_does_not_renew() {
    let mut set = InterestSet::new(InterestConfig::DEFAULT);
    set.declare_kind(1, InterestTtl::Once).unwrap();
    let mut out = InterestOut::new();
    ready(&mut set, &mut out);
    set.set_view(1, &[key(1, 1)], 0, &mut out).unwrap();
    let batch = out.subscribe[0].clone();
    out.clear();
    set.on_reply(batch.req_id, batch.cancel_gen, true, 0, &mut out);
    assert!(set.next_due_ms().is_none());
    set.tick(60_000, &mut out);
    assert!(out.subscribe.is_empty());
}
