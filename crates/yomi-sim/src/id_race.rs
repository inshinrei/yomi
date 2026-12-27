use crate::{RngPort, Sim};

#[test]
fn out_of_order_poll_ack_holds() {
    let mut draws = Vec::with_capacity(400);
    for seed in 0..100 {
        let mut sim = Sim::new(seed);
        for _ in 0..4 {
            draws.push(sim.draw().unwrap());
        }
    }
    assert!(yomi_id::out_of_order_poll_ack_holds(&draws));
}
