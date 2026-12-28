mod net;
mod store;

use crate::hash::replay_hash;
use crate::rng::step;
use crate::types::{
    Cap, ClockPort, Event, Fail, Fault, MAX_EVENTS, MAX_FAULTS, ReqId, RngPort, TabId,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FlightKind {
    Ready,
    Delay { ready: u64 },
    Reorder,
    Duplicate,
    RetryAfter { ticks: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Flight {
    req: ReqId,
    body: u64,
    seq: u64,
    kind: FlightKind,
}

pub struct Sim {
    now: u64,
    state: u64,
    next_req: u64,
    next_seq: u64,
    opened: u8,
    holder: Option<TabId>,
    busy_until: u64,
    inflight: Vec<Flight>,
    store: Vec<(u64, u64)>,
    events: Vec<Event>,
    faults: Vec<Fault>,
}

impl Sim {
    pub const fn new(seed: u64) -> Self {
        Self {
            now: 0,
            state: seed,
            next_req: 1,
            next_seq: 1,
            opened: 0,
            holder: None,
            busy_until: 0,
            inflight: Vec::new(),
            store: Vec::new(),
            events: Vec::new(),
            faults: Vec::new(),
        }
    }

    pub fn hash(&self) -> u64 {
        replay_hash(
            &self.store,
            &self.events,
            self.inflight.iter().map(Self::flight_words),
        )
    }

    pub fn faults(&self) -> &[Fault] {
        &self.faults
    }

    pub fn ack(&self, req: ReqId) -> Option<u64> {
        self.events.iter().rev().find_map(|event| match event {
            Event::Ack { req: id, body } if *id == req => Some(*body),
            _ => None,
        })
    }

    fn has_room(&self, len: usize, extra: usize, cap: usize, which: Cap) -> Result<(), Fail> {
        if extra <= cap && len <= cap - extra {
            Ok(())
        } else {
            Err(Fail::Full(which))
        }
    }

    fn push_event(&mut self, event: Event) -> Result<(), Fail> {
        self.has_room(self.events.len(), 1, MAX_EVENTS, Cap::Events)?;
        self.events.push(event);
        Ok(())
    }

    fn push_fault(&mut self, fault: Fault) -> Result<(), Fail> {
        self.has_room(self.faults.len(), 1, MAX_FAULTS, Cap::Faults)?;
        self.faults.push(fault);
        Ok(())
    }

    fn note(&mut self, fault: Fault) {
        if self.faults.len() < MAX_FAULTS {
            self.faults.push(fault);
        }
    }

    fn flight_words(flight: &Flight) -> (u64, u8, u64) {
        let (kind, extra) = match flight.kind {
            FlightKind::Ready => (1, 0),
            FlightKind::Delay { ready } => (2, ready),
            FlightKind::Reorder => (3, 0),
            FlightKind::Duplicate => (4, 0),
            FlightKind::RetryAfter { ticks } => (5, ticks),
        };
        (flight.req.raw(), kind, extra)
    }

    fn known(&self, tab: TabId) -> Result<(), Fail> {
        if usize::from(tab.raw()) < usize::from(self.opened) {
            Ok(())
        } else {
            Err(Fail::UnknownTab)
        }
    }
}

impl yomi_core::ClockPort for Sim {
    fn now_ms(&self) -> u64 {
        self.now
    }
}

impl ClockPort for Sim {
    fn clock(&self) -> u64 {
        self.now
    }

    fn advance(&mut self, by: u64) -> Result<(), Fail> {
        let to = self.now.checked_add(by).ok_or(Fail::Clock)?;
        self.push_event(Event::Advance { to })?;
        self.now = to;
        Ok(())
    }
}

impl RngPort for Sim {
    fn draw(&mut self) -> Result<u64, Fail> {
        let mut state = self.state;
        let value = step(&mut state);
        self.push_event(Event::Draw { value })?;
        self.state = state;
        Ok(value)
    }
}
