pub const MAX_TABS: usize = 8;
pub const MAX_INFLIGHT: usize = 32;
pub const MAX_QUEUE: usize = 32;
pub const MAX_EVENTS: usize = 256;
pub const MAX_STORE: usize = 32;
pub const MAX_FAULTS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReqId(u64);

impl ReqId {
    pub(crate) const fn new(raw: u64) -> Self {
        Self(raw)
    }

    pub(crate) const fn raw(self) -> u64 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TabId(u8);

impl TabId {
    pub(crate) const fn new(raw: u8) -> Self {
        Self(raw)
    }

    pub(crate) const fn raw(self) -> u8 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cap {
    Tabs,
    Inflight,
    Queue,
    Events,
    Store,
    Faults,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fail {
    Full(Cap),
    Clock,
    UnknownReq,
    UnknownTab,
    Faulted,
    LockRefusal,
    NotHolder,
    NeedLock,
    OpfsBusy { until: u64 },
    CrashAtCommit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetFault {
    Drop,
    Delay(u64),
    Reorder,
    Duplicate,
    Retry429(u64),
    CrashAfter200,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    Drop { req: ReqId },
    Delay { req: ReqId, ticks: u64 },
    Reorder { req: ReqId },
    Duplicate { req: ReqId },
    Retry429 { req: ReqId, after: u64 },
    CrashAfter200 { req: ReqId, body: u64 },
    CrashAtCommit { tab: TabId, key: u64, value: u64 },
    LockRefusal { tab: TabId },
    OpfsBusy { tab: TabId, until: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeliverKind {
    Body,
    Retry429(u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Delivery {
    pub req: ReqId,
    pub body: u64,
    pub kind: DeliverKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Event {
    Open { tab: TabId },
    Advance { to: u64 },
    Draw { value: u64 },
    Submit { req: ReqId, body: u64 },
    Deliver { req: ReqId, body: u64 },
    Retry { req: ReqId, after: u64 },
    Ack { req: ReqId, body: u64 },
    Commit { tab: TabId, key: u64, value: u64 },
    CrashCommit { tab: TabId, key: u64, value: u64 },
    Take { tab: TabId },
    Release { tab: TabId, until: u64 },
}

pub trait ClockPort {
    fn clock(&self) -> u64;
    fn advance(&mut self, by: u64) -> Result<(), Fail>;
}

pub trait RngPort {
    fn draw(&mut self) -> Result<u64, Fail>;
}

pub trait NetPort {
    fn submit(&mut self, body: u64) -> Result<ReqId, Fail>;
    fn inject(&mut self, req: ReqId, fault: NetFault) -> Result<(), Fail>;
    fn drain(&mut self) -> Result<Vec<Delivery>, Fail>;
}

pub trait StorePort {
    fn open_tab(&mut self) -> Result<TabId, Fail>;
    fn take_lock(&mut self, tab: TabId) -> Result<(), Fail>;
    fn release(&mut self, tab: TabId, opfs_delay: u64) -> Result<(), Fail>;
    fn commit(&mut self, tab: TabId, key: u64, value: u64) -> Result<(), Fail>;
    fn crash_commit(&mut self, tab: TabId, key: u64, value: u64) -> Result<(), Fail>;
    fn get(&self, key: u64) -> Option<u64>;
}
