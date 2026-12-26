use crate::types::Event;

const OFFSET: u64 = 0xCBF2_9CE4_8422_2325;
const PRIME: u64 = 0x100_0000_01B3;

pub(crate) fn replay_hash(
    store: &[(u64, u64)],
    events: &[Event],
    inflight: impl Iterator<Item = (u64, u8, u64)> + Clone,
) -> u64 {
    let mut hash = OFFSET;
    hash = mix(hash, 1);
    hash = mix(hash, store.len() as u64);
    for (key, value) in store {
        hash = mix(hash, *key);
        hash = mix(hash, *value);
    }
    hash = mix(hash, 2);
    hash = mix(hash, events.len() as u64);
    for event in events {
        hash = mix_event(hash, event);
    }
    hash = mix(hash, 3);
    hash = mix(hash, inflight.clone().count() as u64);
    for (req, kind, extra) in inflight {
        hash = mix(hash, req);
        hash = mix(hash, u64::from(kind));
        hash = mix(hash, extra);
    }
    hash
}

fn mix(hash: u64, value: u64) -> u64 {
    (hash ^ value).wrapping_mul(PRIME)
}

fn mix_event(hash: u64, event: &Event) -> u64 {
    match event {
        Event::Open { tab } => fold(hash, 1, &[u64::from(tab.raw())]),
        Event::Advance { to } => fold(hash, 2, &[*to]),
        Event::Draw { value } => fold(hash, 3, &[*value]),
        Event::Submit { req, body } => fold(hash, 4, &[req.raw(), *body]),
        Event::Deliver { req, body } => fold(hash, 5, &[req.raw(), *body]),
        Event::Retry { req, after } => fold(hash, 6, &[req.raw(), *after]),
        Event::Ack { req, body } => fold(hash, 7, &[req.raw(), *body]),
        Event::Commit { tab, key, value } => fold(hash, 8, &[u64::from(tab.raw()), *key, *value]),
        Event::CrashCommit { tab, key, value } => {
            fold(hash, 9, &[u64::from(tab.raw()), *key, *value])
        }
        Event::Take { tab } => fold(hash, 10, &[u64::from(tab.raw())]),
        Event::Release { tab, until } => fold(hash, 11, &[u64::from(tab.raw()), *until]),
    }
}

fn fold(mut hash: u64, tag: u64, fields: &[u64]) -> u64 {
    hash = mix(hash, tag);
    for field in fields {
        hash = mix(hash, *field);
    }
    hash
}
