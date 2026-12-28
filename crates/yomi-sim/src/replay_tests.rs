use yomi_core::{BlobEffect, Effect};

use crate::{mixed_events, replay};

fn replay_n() -> usize {
    if cfg!(miri) { 40 } else { 1_000 }
}

fn saw(effects: &[Effect], pred: impl Fn(&Effect) -> bool) -> bool {
    effects.iter().any(pred)
}

#[test]
fn mixed_events_replay_three_times() {
    let events = mixed_events(11, replay_n());
    let first = replay(11, &events);
    let second = replay(11, &events);
    let third = replay(11, &events);
    assert_eq!(first, second);
    assert_eq!(second, third);
    assert!(!first.effects.is_empty());
    assert!(saw(&first.effects, |effect| matches!(
        effect,
        Effect::DbWriteBatch { .. }
    )));
    assert!(saw(&first.effects, |effect| matches!(
        effect,
        Effect::DbRead { .. }
    )));
    assert!(saw(&first.effects, |effect| matches!(
        effect,
        Effect::EmitQueryDeltas { .. }
    )));
    assert!(saw(&first.effects, |effect| matches!(
        effect,
        Effect::Blob(BlobEffect::Stat { .. } | BlobEffect::Evict { .. })
    )));
    if !cfg!(miri) {
        assert!(first.dropped > 0);
        assert!(!first.step_errors.is_empty());
        assert!(!first.drain_errors.is_empty());
        assert_eq!(first.lanes, 0b1111);
        assert_eq!(first.hash, SEED_11_HASH);
    }
}

const SEED_11_HASH: u64 = 12_203_082_350_640_724_246;

#[test]
fn different_seeds_diverge() {
    if cfg!(miri) {
        return;
    }
    let left = replay(11, &mixed_events(11, 64));
    let right = replay(12, &mixed_events(12, 64));
    assert_ne!(left.hash, right.hash);
}
