#![cfg(test)]

use yomi_net::{StreamCmd, StreamKey, StreamKind, StreamMachine, StreamOut, StreamSync};

use crate::{Answer, ClockPort, NetFault, NetPort, ReqId, Sim};

const URL: &str = "https://stream.example/sse";
const KEY: StreamKey = StreamKey(7);

struct Host {
    sim: Sim,
    machine: StreamMachine,
    cancel: yomi_prim::CancelGen,
    out: StreamOut,
    frames: Vec<(ReqId, u64)>,
    catch: Option<(ReqId, yomi_prim::CancelGen)>,
    applied: Vec<u64>,
}

impl Host {
    fn ready(seed: u64) -> Self {
        let sim = Sim::new(seed);
        let mut machine = StreamMachine::new(StreamKind::Sse, yomi_net::StreamConfig::DEFAULT);
        let mut out = StreamOut::new();
        machine.set_session_live(true, sim.clock(), &mut out);
        machine.set_online(true, sim.clock(), &mut out);
        machine.set_url(URL, sim.clock(), &mut out).unwrap();
        machine
            .add_stream(KEY, None, sim.clock(), &mut out)
            .unwrap();
        let cancel = connect_gen(&out);
        machine.on_connected(cancel, sim.clock(), &mut out);
        Self {
            sim,
            machine,
            cancel,
            out,
            frames: Vec::new(),
            catch: None,
            applied: Vec::new(),
        }
    }

    fn push_frame(&mut self, seq: u64) {
        let req = self.sim.submit(seq).unwrap();
        self.frames.push((req, seq));
    }

    fn drop_seq(&mut self, seq: u64) {
        let req = self
            .frames
            .iter()
            .rev()
            .find(|(_, held)| *held == seq)
            .map(|(req, _)| *req)
            .expect("frame");
        self.sim.inject(req, NetFault::Drop).unwrap();
    }

    fn drain_frames(&mut self) {
        let delivered = self.sim.drain().unwrap();
        for delivery in delivered {
            if let Some((_, seq)) = self.frames.iter().find(|(req, _)| *req == delivery.req) {
                match delivery.answer {
                    Answer::Body(_) => {
                        self.machine.on_frame(
                            self.cancel,
                            KEY,
                            *seq,
                            seq.to_le_bytes().to_vec(),
                            self.sim.clock(),
                            &mut self.out,
                        );
                    }
                    Answer::Retry429(_) => {}
                }
            }
        }
        self.note_catch();
        self.apply_delivered();
    }

    fn note_catch(&mut self) {
        for sync in &self.out.sync {
            if let StreamSync::CatchUp {
                from_seq,
                catch_gen,
                ..
            } = sync
            {
                let req = self.sim.submit(*from_seq).unwrap();
                self.catch = Some((req, *catch_gen));
            }
        }
    }

    fn apply_delivered(&mut self) {
        for frame in self.out.deliver.drain(..) {
            self.applied.push(frame.seq);
        }
    }

    fn finish_catch(&mut self, seq: u64) {
        let delivered = self.sim.drain().unwrap();
        let Some((req, catch_gen)) = self.catch else {
            panic!("catch-up");
        };
        assert!(delivered.iter().any(|delivery| delivery.req == req));
        self.out.clear();
        self.machine.on_catch_up(
            catch_gen,
            KEY,
            vec![(seq, seq.to_le_bytes().to_vec())],
            self.sim.clock(),
            &mut self.out,
        );
        self.apply_delivered();
    }
}

fn connect_gen(out: &StreamOut) -> yomi_prim::CancelGen {
    match &out.cmd[0] {
        StreamCmd::Connect { cancel_gen, .. } => *cancel_gen,
        StreamCmd::Close { .. } | StreamCmd::Heartbeat { .. } => panic!("connect"),
    }
}

#[test]
fn sim_dropped_frame_requests_catch_up_before_applying_seq_12() {
    let mut host = Host::ready(41);
    for seq in 1..=10 {
        host.push_frame(seq);
        host.drain_frames();
    }
    assert_eq!(host.applied, (1..=10).collect::<Vec<_>>());
    host.out.clear();
    host.push_frame(11);
    host.drop_seq(11);
    host.push_frame(12);
    host.drain_frames();
    assert!(
        host.applied.iter().all(|seq| *seq != 12),
        "seq 12 must stay unapplied until catch-up fills 11"
    );
    assert_eq!(host.applied, (1..=10).collect::<Vec<_>>());
    assert!(host.out.sync.iter().any(|sync| matches!(
        sync,
        StreamSync::CatchUp {
            stream: KEY,
            from_seq: 11,
            to_seq: Some(11),
            ..
        }
    )));
    host.finish_catch(11);
    assert_eq!(host.applied, (1..=12).collect::<Vec<_>>());
}

#[test]
fn sim_clock_drives_sse_idle_reconnect() {
    let mut host = Host::ready(42);
    let due = host.machine.next_due_ms().expect("idle");
    host.sim
        .advance(due.saturating_sub(host.sim.clock()))
        .unwrap();
    host.out.clear();
    host.machine.tick(host.sim.clock(), &mut host.out);
    assert!(matches!(host.out.cmd[0], StreamCmd::Close { .. }));
    let retry = host.machine.next_due_ms().expect("backoff");
    host.sim
        .advance(retry.saturating_sub(host.sim.clock()))
        .unwrap();
    host.out.clear();
    host.machine.tick(host.sim.clock(), &mut host.out);
    assert!(matches!(host.out.cmd[0], StreamCmd::Connect { .. }));
}
