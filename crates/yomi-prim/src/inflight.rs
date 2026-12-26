use hashbrown::HashMap;
use smallvec::SmallVec;

use crate::hash::PrimBuildHasher;
use crate::policy::Full;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlightRole {
    Leader,
    Follower,
}

pub struct InFlightTable<K, WaiterId> {
    map: HashMap<K, SmallVec<[WaiterId; 4]>, PrimBuildHasher>,
    max_keys: usize,
}

impl<K, WaiterId> InFlightTable<K, WaiterId>
where
    K: Eq + core::hash::Hash,
{
    pub fn with_capacity(max_keys: usize) -> Self {
        Self {
            map: HashMap::with_capacity_and_hasher(max_keys, PrimBuildHasher),
            max_keys,
        }
    }

    pub fn join_or_start(
        &mut self,
        key: K,
        waiter: WaiterId,
    ) -> Result<FlightRole, Full<WaiterId>> {
        if let Some(waiters) = self.map.get_mut(&key) {
            waiters.push(waiter);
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
    use crate::policy::Full;

    #[test]
    fn leader_then_followers_and_cap() {
        let mut table = InFlightTable::with_capacity(1);
        assert_eq!(table.join_or_start(1, 10), Ok(FlightRole::Leader));
        assert_eq!(table.join_or_start(1, 11), Ok(FlightRole::Follower));
        assert_eq!(table.join_or_start(2, 12), Err(Full(12)));
        let done = table.finish(&1).unwrap();
        assert_eq!(done.as_slice(), &[10, 11]);
        assert!(table.finish(&1).is_none());
        assert_eq!(table.join_or_start(2, 12), Ok(FlightRole::Leader));

        let mut table = InFlightTable::<u8, u8>::with_capacity(0);
        assert_eq!(table.join_or_start(1, 1), Err(Full(1)));
    }
}
