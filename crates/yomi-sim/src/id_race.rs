use crate::{Answer, NetFault, NetPort, RngPort, Sim};
use yomi_id::{BindOutcome, EntityKind, IdMap};

#[test]
fn out_of_order_poll_ack_holds() {
    for seed in 0..100u64 {
        let mut sim = Sim::new(seed);
        let mut map = IdMap::new();
        let kind = EntityKind((seed as u16) % 40 + 1);
        for entity in 0..4u64 {
            let draw = sim.draw().unwrap();
            let remote = (seed * 13 + entity + 1) as i64;
            drive(&mut sim, &mut map, kind, remote, draw);
        }
        assert_eq!(map.len(), 4);
    }
}

fn drive(sim: &mut Sim, map: &mut IdMap, kind: EntityKind, remote: i64, draw: u64) {
    let optimistic = map.mint_local::<()>(kind);
    let poll_first = draw & 1 == 0;
    let prefer_holder = draw & 2 == 2;
    let poll = sim.submit(0).unwrap();
    let ack = sim.submit(1).unwrap();
    let lead = if poll_first { poll } else { ack };
    sim.inject(lead, NetFault::Reorder).unwrap();
    let delivered = sim.drain().unwrap();
    assert_eq!(delivered.len(), 2);
    let mut winner = optimistic;
    let mut polled = None;
    let mut dropped = None;
    for step in &delivered {
        match step.answer {
            Answer::Body(0) => match yomi_id::poll_i64(map, kind, remote) {
                BindOutcome::Minted(id) => {
                    assert!(poll_first);
                    polled = Some(id);
                }
                BindOutcome::Existing(id) => {
                    assert!(!poll_first);
                    assert_eq!(id, winner);
                }
                other => panic!("poll {other:?}"),
            },
            Answer::Body(1) => match yomi_id::ack_i64(map, kind, optimistic, remote, prefer_holder)
            {
                BindOutcome::Existing(id) => {
                    assert!(!poll_first);
                    assert_eq!(id, optimistic);
                    winner = id;
                }
                BindOutcome::Collapsed {
                    winner: won,
                    dropped: drop,
                } => {
                    assert!(poll_first);
                    let seen = polled.expect("poll");
                    let expect = if prefer_holder { seen } else { optimistic };
                    let other = if prefer_holder { optimistic } else { seen };
                    assert_eq!(won, expect);
                    assert_eq!(drop, other);
                    assert_eq!(map.canonical(kind, drop), won);
                    winner = won;
                    dropped = Some(drop);
                }
                other => panic!("ack {other:?}"),
            },
            other => panic!("delivery {other:?}"),
        }
    }
    if let Some(drop) = dropped {
        assert_eq!(
            yomi_id::ack_i64(map, kind, drop, remote, prefer_holder),
            BindOutcome::Existing(winner)
        );
    }
    assert_eq!(
        yomi_id::ack_i64(map, kind, winner, remote, prefer_holder),
        BindOutcome::Existing(winner)
    );
    assert_eq!(
        yomi_id::poll_i64(map, kind, remote),
        BindOutcome::Existing(winner)
    );
    assert_eq!(yomi_id::read_i64(map, kind, winner), Some(remote));
    assert_eq!(yomi_id::read_i64(map, kind, optimistic), Some(remote));
}
