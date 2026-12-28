#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum CoreError {
    Reducer = 1,
    BadPayload = 2,
    ScheduleFull = 3,
    ScratchFull = 4,
    EffectLimitExceeded = 5,
    WorkTooLarge = 6,
}
