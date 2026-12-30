use yomi_prim::{FlightRole, Full, InFlightTable, Leave};

use crate::types::{FlightKey, HttpCall, HttpMethod};

pub(crate) const FLIGHT_CAP: usize = 1_024;

pub(crate) struct Flights {
    table: InFlightTable<FlightKey, u64>,
}

impl Flights {
    pub(crate) fn new() -> Self {
        Self {
            table: InFlightTable::with_capacity(FLIGHT_CAP),
        }
    }

    pub(crate) fn join(&mut self, key: FlightKey, waiter: u64) -> Result<FlightRole, Full<u64>> {
        self.table.join_or_start(key, waiter)
    }

    pub(crate) fn finish(&mut self, key: FlightKey) -> Option<smallvec::SmallVec<[u64; 4]>> {
        self.table.finish(&key)
    }

    pub(crate) fn leave(&mut self, key: FlightKey, waiter: u64) -> Leave {
        self.table.leave(&key, &waiter)
    }

    pub(crate) fn clear(&mut self) {
        self.table = InFlightTable::with_capacity(FLIGHT_CAP);
    }
}

pub(crate) fn flight_key(call: &HttpCall) -> Option<FlightKey> {
    match (call.dedupe, call.method) {
        (Some(key), HttpMethod::Get | HttpMethod::Head) => Some(key),
        _ => None,
    }
}
