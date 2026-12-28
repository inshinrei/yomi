pub trait ClockPort {
    fn now_ms(&self) -> u64;
}

pub trait RngPort {
    fn next_u64(&mut self) -> u64;
}
