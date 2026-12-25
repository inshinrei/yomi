use std::hint::black_box;
use std::time::Instant;

use super::{Arm, Report, TagSnap};
use crate::alloc::AllocTag;

const DATASET: u64 = 8000;
const WARMUP: u16 = 4;
const SAMPLES: usize = 32;
const CI_SEED: u64 = 0xF005;
const CI_DRAWS: u16 = 256;
const ARM_A: u64 = 0x9E37_79B9;
const ARM_B: u64 = 0xBF58_476D_1CE4_E5B9;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeasureFail {
    Empty,
    Uncounted,
}

pub fn measure(
    dataset: u64,
    warmup: u16,
    samples: &mut [u64],
    body: &mut dyn FnMut(u64) -> u64,
) -> Result<([TagSnap; 5], [TagSnap; 5]), MeasureFail> {
    if !counting_alloc() {
        return Err(MeasureFail::Uncounted);
    }
    if samples.is_empty() {
        return Err(MeasureFail::Empty);
    }
    for _ in 0..warmup {
        let value = body(black_box(dataset));
        black_box(value);
    }
    let before = snap();
    for slot in samples.iter_mut() {
        let start = clock();
        let value = body(black_box(dataset));
        let stop = clock();
        black_box(value);
        *slot = elapsed_ns(start, stop);
    }
    let after = snap();
    Ok((before, after))
}

fn counting_alloc() -> bool {
    cfg!(any(test, feature = "count-alloc"))
}

pub fn run_sample() -> Result<Report, MeasureFail> {
    let mut a_samples = vec![0u64; SAMPLES];
    let mut b_samples = vec![0u64; SAMPLES];
    let (a_before, a_after) = measure(DATASET, WARMUP, &mut a_samples, &mut |steps| {
        mix(steps, ARM_A)
    })?;
    let (b_before, b_after) = measure(DATASET, WARMUP, &mut b_samples, &mut |steps| {
        mix(steps, ARM_B)
    })?;
    Ok(Report {
        dataset: DATASET,
        warmup: WARMUP,
        ci_seed: CI_SEED,
        ci_draws: CI_DRAWS,
        arms: [
            Arm {
                samples: a_samples,
                before: a_before,
                after: a_after,
            },
            Arm {
                samples: b_samples,
                before: b_before,
                after: b_after,
            },
        ],
    })
}

fn mix(steps: u64, salt: u64) -> u64 {
    let mut state = salt;
    let mut left = steps;
    while left > 0 {
        state = state.wrapping_add(left);
        state ^= salt;
        state = state.wrapping_mul(salt | 1);
        state ^= state >> 30;
        state = black_box(state);
        left -= 1;
    }
    state
}

fn snap() -> [TagSnap; 5] {
    let tags = [
        AllocTag::Ours,
        AllocTag::Scratch,
        AllocTag::Storage,
        AllocTag::Wire,
        AllocTag::Host,
    ];
    let mut out = [TagSnap { count: 0, live: 0 }; 5];
    for (index, tag) in tags.iter().enumerate() {
        out[index] = TagSnap {
            count: tag.count(),
            live: tag.live_bytes(),
        };
    }
    out
}

#[allow(clippy::disallowed_methods)]
fn clock() -> Instant {
    Instant::now()
}

fn elapsed_ns(start: Instant, stop: Instant) -> u64 {
    let nanos = stop.saturating_duration_since(start).as_nanos();
    u64::try_from(nanos).unwrap_or(u64::MAX)
}
