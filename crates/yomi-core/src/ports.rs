/// Host or sim clock. `CoreEngine::step` treats its `now_ms` argument as the
/// single authoritative clock for `StepCtx::now_ms` and `DomainReducer::on_timer`.
pub trait ClockPort {
    fn now_ms(&self) -> u64;
}

pub trait RngPort {
    fn next_u64(&mut self) -> u64;
}
