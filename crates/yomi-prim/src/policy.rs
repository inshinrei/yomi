#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverflowPolicy {
    Coalesce,
    Backpressure,
    EvictOldest,
    DropLowPriority,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Counter {
    QueueFull,
    Coalesced,
    BatchFlushed,
    LowPrioDropped,
    RingFull,
    InFlightDeduped,
    BlobEvictions,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Full<T>(pub T);
