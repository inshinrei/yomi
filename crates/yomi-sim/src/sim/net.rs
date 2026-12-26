use super::{Flight, FlightKind, Sim};
use crate::types::{
    Answer, Cap, Delivery, Event, Fail, Fault, MAX_EVENTS, MAX_FAULTS, MAX_INFLIGHT, MAX_QUEUE,
    NetFault, NetPort, ReqId,
};

impl NetPort for Sim {
    fn submit(&mut self, body: u64) -> Result<ReqId, Fail> {
        self.has_room(self.inflight.len(), 1, MAX_INFLIGHT, Cap::Inflight)?;
        self.has_room(self.events.len(), 1, MAX_EVENTS, Cap::Events)?;
        let req_next = self
            .next_req
            .checked_add(1)
            .ok_or(Fail::Full(Cap::Inflight))?;
        let seq_next = self
            .next_seq
            .checked_add(1)
            .ok_or(Fail::Full(Cap::Inflight))?;
        let req = ReqId::new(self.next_req);
        let seq = self.next_seq;
        self.next_req = req_next;
        self.next_seq = seq_next;
        self.events.push(Event::Submit { req, body });
        self.inflight.push(Flight {
            req,
            body,
            seq,
            kind: FlightKind::Ready,
        });
        Ok(req)
    }

    fn inject(&mut self, req: ReqId, fault: NetFault) -> Result<(), Fail> {
        let index = self.pos(req)?;
        let is_ready = matches!(self.inflight[index].kind, FlightKind::Ready);
        if !is_ready && !matches!(fault, NetFault::Drop) {
            return Err(Fail::Faulted);
        }
        let body = self.inflight[index].body;
        match fault {
            NetFault::Drop => {
                self.push_fault(Fault::Drop { req })?;
                self.inflight.remove(index);
            }
            NetFault::Delay(ticks) => {
                let ready = self.now.checked_add(ticks).ok_or(Fail::Clock)?;
                self.push_fault(Fault::Delay { req, ticks })?;
                self.inflight[index].kind = FlightKind::Delay { ready };
            }
            NetFault::Reorder => {
                self.push_fault(Fault::Reorder { req })?;
                self.inflight[index].kind = FlightKind::Reorder;
            }
            NetFault::Duplicate => {
                self.push_fault(Fault::Duplicate { req })?;
                self.inflight[index].kind = FlightKind::Duplicate;
            }
            NetFault::Retry429(after) => {
                self.push_fault(Fault::Retry429 { req, after })?;
                self.inflight[index].kind = FlightKind::RetryAfter { ticks: after };
            }
            NetFault::CrashAfter200 => {
                self.has_room(self.faults.len(), 1, MAX_FAULTS, Cap::Faults)?;
                self.has_room(self.events.len(), 1, MAX_EVENTS, Cap::Events)?;
                self.faults.push(Fault::CrashAfter200 { req, body });
                self.events.push(Event::Ack { req, body });
                self.inflight.remove(index);
            }
        }
        Ok(())
    }

    fn drain(&mut self) -> Result<Vec<Delivery>, Fail> {
        let mut batch: Vec<Flight> = self
            .inflight
            .iter()
            .copied()
            .filter(|flight| deliverable(self.now, *flight))
            .collect();
        batch.sort_by(|left, right| {
            rank(left.kind)
                .cmp(&rank(right.kind))
                .then(left.seq.cmp(&right.seq))
        });
        let event_room = MAX_EVENTS.saturating_sub(self.events.len());
        let mut used = 0;
        let mut keep = 0;
        for flight in &batch {
            let count = copies(flight.kind);
            if used + count > MAX_QUEUE || used + count > event_room {
                break;
            }
            keep += 1;
            used += count;
        }
        if keep == 0 {
            if batch.is_empty() {
                return Ok(Vec::new());
            }
            if copies(batch[0].kind) > event_room {
                return Err(Fail::Full(Cap::Events));
            }
            return Err(Fail::Full(Cap::Queue));
        }
        batch.truncate(keep);
        let mut out = Vec::with_capacity(used);
        for flight in &batch {
            emit(flight, &mut self.events, &mut out);
        }
        self.inflight
            .retain(|flight| batch.iter().all(|done| done.req != flight.req));
        Ok(out)
    }
}

impl Sim {
    fn pos(&self, req: ReqId) -> Result<usize, Fail> {
        self.inflight
            .iter()
            .position(|flight| flight.req == req)
            .ok_or(Fail::UnknownReq)
    }
}

fn deliverable(now: u64, flight: Flight) -> bool {
    match flight.kind {
        FlightKind::Delay { ready } => now >= ready,
        FlightKind::Ready
        | FlightKind::Reorder
        | FlightKind::Duplicate
        | FlightKind::RetryAfter { .. } => true,
    }
}

fn rank(kind: FlightKind) -> u8 {
    match kind {
        FlightKind::Reorder => 0,
        _ => 1,
    }
}

fn copies(kind: FlightKind) -> usize {
    match kind {
        FlightKind::Duplicate => 2,
        _ => 1,
    }
}

fn emit(flight: &Flight, events: &mut Vec<Event>, out: &mut Vec<Delivery>) {
    match flight.kind {
        FlightKind::RetryAfter { ticks } => {
            out.push(Delivery {
                req: flight.req,
                answer: Answer::Retry429(ticks),
            });
            events.push(Event::Retry {
                req: flight.req,
                after: ticks,
            });
        }
        FlightKind::Duplicate => {
            for _ in 0..2 {
                push_body(flight, events, out);
            }
        }
        FlightKind::Ready | FlightKind::Delay { .. } | FlightKind::Reorder => {
            push_body(flight, events, out);
        }
    }
}

fn push_body(flight: &Flight, events: &mut Vec<Event>, out: &mut Vec<Delivery>) {
    out.push(Delivery {
        req: flight.req,
        answer: Answer::Body(flight.body),
    });
    events.push(Event::Deliver {
        req: flight.req,
        body: flight.body,
    });
}
