use hashbrown::HashMap;
use smallvec::SmallVec;

use crate::hash::PrimBuildHasher;
use crate::policy::{Counter, Full};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlightRole {
    Leader,
    Follower,
}

pub struct InFlightTable<K, WaiterId> {
    map: HashMap<K, SmallVec<[WaiterId; 4]>, PrimBuildHasher>,
    max_keys: usize,
    in_flight_deduped: u64,
}

impl<K, WaiterId> InFlightTable<K, WaiterId>
where
    K: Eq + core::hash::Hash,
{
    pub const MAX_WAITERS: usize = 1024;

    pub fn with_capacity(max_keys: usize) -> Self {
        Self {
            map: HashMap::with_capacity_and_hasher(max_keys, PrimBuildHasher),
            max_keys,
            in_flight_deduped: 0,
        }
    }

    #[inline]
    pub fn count(&self, counter: Counter) -> u64 {
        match counter {
            Counter::InFlightDeduped => self.in_flight_deduped,
            _ => 0,
        }
    }

    pub fn join_or_start(
        &mut self,
        key: K,
        waiter: WaiterId,
    ) -> Result<FlightRole, Full<WaiterId>> {
        if let Some(waiters) = self.map.get_mut(&key) {
            if waiters.len() >= Self::MAX_WAITERS {
                return Err(Full(waiter));
            }
            waiters.push(waiter);
            self.in_flight_deduped = self.in_flight_deduped.saturating_add(1);
            return Ok(FlightRole::Follower);
        }
        if self.map.len() >= self.max_keys {
            return Err(Full(waiter));
        }
        let mut waiters = SmallVec::new();
        waiters.push(waiter);
        self.map.insert(key, waiters);
        Ok(FlightRole::Leader)
    }

    pub fn finish(&mut self, key: &K) -> Option<SmallVec<[WaiterId; 4]>> {
        self.map.remove(key)
    }
}

#[cfg(test)]
mod tests {
    use super::{FlightRole, InFlightTable};
    use crate::policy::{Counter, Full};

    #[test]
    fn leader_then_followers_and_cap() {
        let mut table = InFlightTable::with_capacity(1);
        assert_eq!(table.join_or_start(1, 10), Ok(FlightRole::Leader));
        assert_eq!(table.join_or_start(1, 11), Ok(FlightRole::Follower));
        assert_eq!(table.count(Counter::InFlightDeduped), 1);
        assert_eq!(table.join_or_start(2, 12), Err(Full(12)));
        assert_eq!(table.count(Counter::InFlightDeduped), 1);
        let done = table.finish(&1).unwrap();
        assert_eq!(done.as_slice(), &[10, 11]);
        assert!(table.finish(&1).is_none());
        assert_eq!(table.join_or_start(2, 12), Ok(FlightRole::Leader));

        let mut table = InFlightTable::<u8, u8>::with_capacity(0);
        assert_eq!(table.join_or_start(1, 1), Err(Full(1)));
        assert_eq!(table.count(Counter::InFlightDeduped), 0);
    }

    #[test]
    fn waiter_list_stops_at_1024() {
        let mut table = InFlightTable::with_capacity(1);
        assert_eq!(table.join_or_start(1u32, 0u32), Ok(FlightRole::Leader));
        let mut id = 1u32;
        while id < InFlightTable::<u32, u32>::MAX_WAITERS as u32 {
            assert_eq!(table.join_or_start(1, id), Ok(FlightRole::Follower));
            id += 1;
        }
        assert_eq!(table.join_or_start(1, 1_000_000), Err(Full(1_000_000)));
        assert_eq!(
            table.count(Counter::InFlightDeduped),
            (InFlightTable::<u32, u32>::MAX_WAITERS - 1) as u64
        );
        let done = table.finish(&1).unwrap();
        assert_eq!(done.len(), InFlightTable::<u32, u32>::MAX_WAITERS);
    }
}
