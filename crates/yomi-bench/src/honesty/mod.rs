mod sample;
mod text;

#[cfg(test)]
mod tests;

pub use sample::{MeasureFail, measure, run_sample};
pub use text::{ParseFail, parse, render};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TagSnap {
    count: u64,
    live: u64,
}

impl TagSnap {
    pub const fn count(self) -> u64 {
        self.count
    }

    pub const fn live(self) -> u64 {
        self.live
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Arm {
    samples: Vec<u64>,
    before: [TagSnap; 5],
    after: [TagSnap; 5],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    dataset: u64,
    warmup: u16,
    ci_seed: u64,
    ci_draws: u16,
    arms: [Arm; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spread {
    pub median_ns: u64,
    pub p99_ns: u64,
    pub ci95_low_ns: u64,
    pub ci95_high_ns: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArmId {
    A,
    B,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol {
    Dataset,
    Warmup,
    Samples,
    Seed,
    Draws,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gate {
    Hold,
    Regress(ArmId),
    Alloc(ArmId),
    Protocol(Protocol),
}

pub(super) const MAX_SAMPLES: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProveFail {
    Median,
    P99,
    Ci,
    Gate,
    HoldA,
    RegressA,
    HoldB,
    RegressB,
    Dataset,
}

pub fn arm_spread(report: &Report, arm: ArmId) -> Option<Spread> {
    spread(
        &report.arms[arm_slot(arm)].samples,
        report.ci_seed,
        report.ci_draws,
    )
}

pub fn spread(samples: &[u64], seed: u64, draws: u16) -> Option<Spread> {
    if seed == 0 || draws == 0 {
        return None;
    }
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    let median_ns = median_of_sorted(&sorted)?;
    let p99_at = order_index(sorted.len(), 99, 100)?;
    let p99_ns = sorted.get(p99_at).copied()?;
    let boots = bootstrap(samples, seed, draws)?;
    let low_at = order_index(boots.len(), 25, 1000)?;
    let high_at = order_index(boots.len(), 975, 1000)?;
    Some(Spread {
        median_ns,
        p99_ns,
        ci95_low_ns: boots.get(low_at).copied()?,
        ci95_high_ns: boots.get(high_at).copied()?,
    })
}

pub fn gate(baseline: &Report, candidate: &Report) -> Gate {
    if let Some(kind) = protocol_delta(baseline, candidate) {
        return Gate::Protocol(kind);
    }
    match regressed(baseline, candidate) {
        Ok(Some(arm)) => return Gate::Regress(arm),
        Ok(None) => {}
        Err(kind) => return Gate::Protocol(kind),
    }
    if let Some(arm) = alloc_regressed(baseline, candidate) {
        return Gate::Alloc(arm);
    }
    Gate::Hold
}

pub fn retarget(report: &Report, arm: ArmId, median: u64) -> Report {
    let mut next = report.clone();
    let slot = arm_slot(arm);
    next.arms[slot].samples.fill(median);
    next
}

pub fn prove(report: &Report) -> Result<(), ProveFail> {
    let a = spread(&report.arms[0].samples, report.ci_seed, report.ci_draws)
        .ok_or(ProveFail::Median)?;
    let b = spread(&report.arms[1].samples, report.ci_seed, report.ci_draws)
        .ok_or(ProveFail::Median)?;
    if a.median_ns == 0 || b.median_ns == 0 {
        return Err(ProveFail::Median);
    }
    if a.p99_ns < a.median_ns || b.p99_ns < b.median_ns {
        return Err(ProveFail::P99);
    }
    if !interval_holds(a) || !interval_holds(b) {
        return Err(ProveFail::Ci);
    }
    if gate(report, report) != Gate::Hold {
        return Err(ProveFail::Gate);
    }
    injected(report, ArmId::A, a.median_ns)?;
    injected(report, ArmId::B, b.median_ns)?;
    let mut shifted = report.clone();
    shifted.dataset = report.dataset.wrapping_add(1);
    if gate(report, &shifted) != Gate::Protocol(Protocol::Dataset) {
        return Err(ProveFail::Dataset);
    }
    Ok(())
}

fn median(samples: &[u64]) -> Option<u64> {
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    median_of_sorted(&sorted)
}

fn median_of_sorted(sorted: &[u64]) -> Option<u64> {
    if sorted.is_empty() {
        return None;
    }
    sorted.get(sorted.len() / 2).copied()
}

fn order_index(n: usize, numer: u128, denom: u128) -> Option<usize> {
    if denom == 0 {
        return None;
    }
    let width = u128::try_from(n).ok()?;
    if width == 0 {
        return None;
    }
    let product = numer.checked_mul(width)?;
    let span = denom.checked_sub(1)?;
    let ceil_div = product.checked_add(span)?.checked_div(denom)?;
    let raw = ceil_div.saturating_sub(1);
    let last = width - 1;
    usize::try_from(raw.min(last)).ok()
}

fn exceeds_tenth(baseline: u64, candidate: u64) -> bool {
    u128::from(candidate) * 10 > u128::from(baseline) * 11
}

fn xorshift(mut state: u64) -> u64 {
    state ^= state << 13;
    state ^= state >> 7;
    state ^= state << 17;
    state
}

fn bootstrap(samples: &[u64], seed: u64, draws: u16) -> Option<Vec<u64>> {
    let n_u = u64::try_from(samples.len()).ok()?;
    if n_u == 0 || seed == 0 || draws == 0 {
        return None;
    }
    let mut state = seed;
    let mut picked = vec![0u64; samples.len()];
    let mut medians = Vec::with_capacity(usize::from(draws));
    for _ in 0..draws {
        for slot in &mut picked {
            state = xorshift(state);
            if state == 0 {
                return None;
            }
            let pick = usize::try_from(state % n_u).ok()?;
            *slot = *samples.get(pick)?;
        }
        picked.sort_unstable();
        medians.push(median_of_sorted(&picked)?);
    }
    medians.sort_unstable();
    Some(medians)
}

fn protocol_delta(baseline: &Report, candidate: &Report) -> Option<Protocol> {
    if baseline.dataset != candidate.dataset {
        return Some(Protocol::Dataset);
    }
    if baseline.warmup != candidate.warmup {
        return Some(Protocol::Warmup);
    }
    if baseline.arms[0].samples.len() != candidate.arms[0].samples.len()
        || baseline.arms[1].samples.len() != candidate.arms[1].samples.len()
        || baseline.arms.iter().any(|arm| arm.samples.is_empty())
        || candidate.arms.iter().any(|arm| arm.samples.is_empty())
    {
        return Some(Protocol::Samples);
    }
    if baseline.ci_seed != candidate.ci_seed {
        return Some(Protocol::Seed);
    }
    if baseline.ci_draws != candidate.ci_draws {
        return Some(Protocol::Draws);
    }
    None
}

fn regressed(baseline: &Report, candidate: &Report) -> Result<Option<ArmId>, Protocol> {
    let arms = [ArmId::A, ArmId::B];
    for (index, arm) in arms.into_iter().enumerate() {
        let base = median(&baseline.arms[index].samples).ok_or(Protocol::Samples)?;
        let cand = median(&candidate.arms[index].samples).ok_or(Protocol::Samples)?;
        if exceeds_tenth(base, cand) {
            return Ok(Some(arm));
        }
    }
    Ok(None)
}

fn alloc_regressed(baseline: &Report, candidate: &Report) -> Option<ArmId> {
    let arms = [ArmId::A, ArmId::B];
    for (index, arm) in arms.into_iter().enumerate() {
        if alloc_worse(&baseline.arms[index], &candidate.arms[index]) {
            return Some(arm);
        }
    }
    None
}

fn alloc_worse(baseline: &Arm, candidate: &Arm) -> bool {
    (0..baseline.before.len()).any(|index| {
        tag_delta(candidate.before[index].count, candidate.after[index].count)
            > tag_delta(baseline.before[index].count, baseline.after[index].count)
            || tag_delta(candidate.before[index].live, candidate.after[index].live)
                > tag_delta(baseline.before[index].live, baseline.after[index].live)
    })
}

pub(super) fn tag_delta(before: u64, after: u64) -> i128 {
    i128::from(after) - i128::from(before)
}

fn arm_slot(arm: ArmId) -> usize {
    match arm {
        ArmId::A => 0,
        ArmId::B => 1,
    }
}

fn interval_holds(stats: Spread) -> bool {
    stats.ci95_low_ns <= stats.median_ns && stats.median_ns <= stats.ci95_high_ns
}

fn injected(report: &Report, arm: ArmId, median: u64) -> Result<(), ProveFail> {
    let (hold_fail, regress_fail) = match arm {
        ArmId::A => (ProveFail::HoldA, ProveFail::RegressA),
        ArmId::B => (ProveFail::HoldB, ProveFail::RegressB),
    };
    let Some(hold_at) = median.checked_add(median / 10) else {
        return Err(hold_fail);
    };
    let Some(regress_at) = hold_at.checked_add(1) else {
        return Err(regress_fail);
    };
    if gate(report, &retarget(report, arm, hold_at)) != Gate::Hold {
        return Err(hold_fail);
    }
    if gate(report, &retarget(report, arm, regress_at)) != Gate::Regress(arm) {
        return Err(regress_fail);
    }
    Ok(())
}
