use crate::{mixed_events, replay};

fn replay_n() -> usize {
    if cfg!(miri) { 40 } else { 1_000 }
}

#[test]
fn mixed_events_replay_three_times() {
    let events = mixed_events(11, replay_n());
    let first = replay(&events);
    let second = replay(&events);
    let third = replay(&events);
    assert_eq!(first.effects, second.effects);
    assert_eq!(second.effects, third.effects);
    assert_eq!(first.hash, second.hash);
    assert_eq!(second.hash, third.hash);
    assert!(!first.effects.is_empty());
}

#[test]
fn different_seeds_diverge() {
    if cfg!(miri) {
        return;
    }
    let left = replay(&mixed_events(11, 64));
    let right = replay(&mixed_events(12, 64));
    assert_ne!(left.hash, right.hash);
}
