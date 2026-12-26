use super::Sim;
use crate::types::{
    Cap, Event, Fail, Fault, MAX_EVENTS, MAX_FAULTS, MAX_STORE, MAX_TABS, StorePort, TabId,
};

impl StorePort for Sim {
    fn open_tab(&mut self) -> Result<TabId, Fail> {
        self.has_room(usize::from(self.opened), 1, MAX_TABS, Cap::Tabs)?;
        let next = self.opened.checked_add(1).ok_or(Fail::Full(Cap::Tabs))?;
        let tab = TabId::new(self.opened);
        self.push_event(Event::Open { tab })?;
        self.opened = next;
        Ok(tab)
    }

    fn take_lock(&mut self, tab: TabId) -> Result<(), Fail> {
        self.known(tab)?;
        if self.holder == Some(tab) {
            return Ok(());
        }
        if self.holder.is_some() {
            self.push_fault(Fault::LockRefusal { tab })?;
            return Err(Fail::LockRefusal);
        }
        self.push_event(Event::Take { tab })?;
        self.holder = Some(tab);
        Ok(())
    }

    fn release(&mut self, tab: TabId, opfs_delay: u64) -> Result<(), Fail> {
        self.known(tab)?;
        if self.holder != Some(tab) {
            return Err(Fail::NotHolder);
        }
        let until = self.now.checked_add(opfs_delay).ok_or(Fail::Clock)?;
        self.push_event(Event::Release { tab, until })?;
        self.holder = None;
        self.busy_until = until;
        Ok(())
    }

    fn commit(&mut self, tab: TabId, key: u64, value: u64) -> Result<(), Fail> {
        self.gate(tab)?;
        self.has_room(self.events.len(), 1, MAX_EVENTS, Cap::Events)?;
        self.write(key, value)?;
        self.events.push(Event::Commit { tab, key, value });
        Ok(())
    }

    fn crash_commit(&mut self, tab: TabId, key: u64, value: u64) -> Result<(), Fail> {
        self.gate(tab)?;
        self.has_room(self.faults.len(), 1, MAX_FAULTS, Cap::Faults)?;
        self.has_room(self.events.len(), 1, MAX_EVENTS, Cap::Events)?;
        self.faults.push(Fault::CrashAtCommit { tab, key, value });
        self.events.push(Event::CrashCommit { tab, key, value });
        Err(Fail::CrashAtCommit)
    }

    fn get(&self, key: u64) -> Option<u64> {
        let index = self.store.partition_point(|(have, _)| *have < key);
        self.store
            .get(index)
            .and_then(|(have, value)| (*have == key).then_some(*value))
    }
}

impl Sim {
    fn gate(&mut self, tab: TabId) -> Result<(), Fail> {
        self.known(tab)?;
        if self.holder.is_some() && self.holder != Some(tab) {
            self.push_fault(Fault::LockRefusal { tab })?;
            return Err(Fail::LockRefusal);
        }
        if self.now < self.busy_until {
            let until = self.busy_until;
            self.push_fault(Fault::OpfsBusy { tab, until })?;
            return Err(Fail::OpfsBusy { until });
        }
        Ok(())
    }

    fn write(&mut self, key: u64, value: u64) -> Result<(), Fail> {
        let index = self.store.partition_point(|(have, _)| *have < key);
        if let Some(pair) = self.store.get_mut(index)
            && pair.0 == key
        {
            pair.1 = value;
            return Ok(());
        }
        self.has_room(self.store.len(), 1, MAX_STORE, Cap::Store)?;
        self.store.insert(index, (key, value));
        Ok(())
    }
}
