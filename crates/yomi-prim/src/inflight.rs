use hashbrown::HashMap;
use smallvec::SmallVec;

use crate::hash::PrimBuildHasher;
use crate::policy::{Counter, Full};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlightRole {
    Leader,
    Follower,
}

/// Result of removing one waiter from a live flight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Leave {
    Missing,
    Kept,
    Last,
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

    pub fn clear(&mut self) {
        self.map.clear();
    }

    pub fn contains_waiter(&self, waiter: &WaiterId) -> bool
    where
        WaiterId: PartialEq,
    {
        self.map
            .values()
            .any(|waiters| waiters.iter().any(|held| held == waiter))
    }

    pub fn key_of(&self, waiter: &WaiterId) -> Option<K>
    where
        K: Clone,
        WaiterId: PartialEq,
    {
        self.map.iter().find_map(|(key, waiters)| {
            waiters
                .iter()
                .any(|held| held == waiter)
                .then(|| key.clone())
        })
    }

    pub fn keys(&self) -> impl Iterator<Item = &K> {
        self.map.keys()
    }

    /// Drop one waiter. The flight stays until the last waiter leaves.
    pub fn leave(&mut self, key: &K, waiter: &WaiterId) -> Leave
    where
        WaiterId: PartialEq,
    {
        let Some(waiters) = self.map.get_mut(key) else {
            return Leave::Missing;
        };
        let Some(index) = waiters.iter().position(|held| held == waiter) else {
            return Leave::Missing;
        };
        waiters.remove(index);
        if waiters.is_empty() {
            self.map.remove(key);
            Leave::Last
        } else {
            Leave::Kept
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{FlightRole, InFlightTable, Leave};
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

    #[test]
    fn leave_keeps_the_flight_until_the_last_waiter() {
        let mut table = InFlightTable::with_capacity(1);
        assert_eq!(table.join_or_start(1, 10), Ok(FlightRole::Leader));
        assert_eq!(table.join_or_start(1, 11), Ok(FlightRole::Follower));
        assert_eq!(table.leave(&1, &10), Leave::Kept);
        assert_eq!(table.leave(&1, &10), Leave::Missing);
        assert_eq!(table.join_or_start(1, 12), Ok(FlightRole::Follower));
        assert_eq!(table.leave(&1, &11), Leave::Kept);
        assert_eq!(table.leave(&1, &12), Leave::Last);
        assert!(table.finish(&1).is_none());
        assert_eq!(table.leave(&1, &12), Leave::Missing);
        assert_eq!(table.join_or_start(1, 13), Ok(FlightRole::Leader));
        table.clear();
        assert!(table.finish(&1).is_none());
        assert_eq!(table.join_or_start(1, 14), Ok(FlightRole::Leader));
        assert!(table.contains_waiter(&14));
        assert_eq!(table.key_of(&14), Some(1));
    }
}
