#![cfg_attr(target_arch = "wasm32", allow(dead_code, unused_imports))]

use yomi_bench::honesty::{self, TagSnap};
use yomi_prim::{CancelGen, CoalescingQueue, DirtyBitset, LocalSpsc, TokenBucket};

const DATASET: u64 = 4096;
const WARMUP: u16 = 4;
const SAMPLES: usize = 32;
const SEED: u64 = 0xF005;
const DRAWS: u16 = 256;
const P99_LIMIT_PS: u64 = 50_000;
const MARK_SUM: u64 = 255 * 256 / 2;

fn main() {
    std::process::exit(run());
}

#[cfg(target_arch = "wasm32")]
fn run() -> i32 {
    0
}

#[cfg(not(target_arch = "wasm32"))]
fn run() -> i32 {
    match native() {
        Ok(()) => 0,
        Err(code) => code,
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn native() -> Result<(), i32> {
    time_put()?;
    time_mark()?;
    time_intersects()?;
    time_next()?;
    time_take()?;
    time_pair()?;
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn time_put() -> Result<(), i32> {
    let mut queue = CoalescingQueue::with_capacity(8);
    match queue.put(1u64, 0u64) {
        Ok(false) => {}
        _ => return Err(1),
    }
    let expected = tri(DATASET);
    time_arm("put", DATASET, expected, &mut |steps| {
        let mut sum = 0u64;
        let mut i = 0u64;
        while i < steps {
            match queue.put(1, i) {
                Ok(true) => sum = sum.wrapping_add(i),
                _ => return u64::MAX,
            }
            i += 1;
        }
        sum
    })?;
    match queue.pop() {
        Some((1, last)) if last == DATASET - 1 => Ok(()),
        _ => {
            eprintln!("put stored value");
            Err(1)
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn time_mark() -> Result<(), i32> {
    let mut bits = DirtyBitset::<4>::default();
    time_arm("mark", DATASET, MARK_SUM, &mut |steps| {
        bits.clear_all();
        let mut i = 0u64;
        while i < steps {
            bits.mark((i as usize) & 255);
            i += 1;
        }
        let mut sum = 0u64;
        for bit in bits.iter_ones() {
            sum = sum.wrapping_add(bit as u64);
        }
        sum
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn time_intersects() -> Result<(), i32> {
    let mut left = DirtyBitset::<4>::default();
    let mut right = DirtyBitset::<4>::default();
    left.mark(1);
    right.mark(1);
    time_arm("intersects", DATASET, DATASET, &mut |steps| {
        let mut hits = 0u64;
        let mut i = 0u64;
        while i < steps {
            if std::hint::black_box(&left).intersects(std::hint::black_box(&right)) {
                hits += 1;
            }
            i += 1;
        }
        hits
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn time_next() -> Result<(), i32> {
    let mut counter = CancelGen::default();
    let expected = tri(DATASET);
    time_arm("next", DATASET, expected, &mut |steps| {
        let mut previous = CancelGen::default();
        let mut sum = 0u64;
        let mut i = 0u64;
        while i < steps {
            let current = counter.next();
            if current == previous || !current.is_current(counter) {
                return u64::MAX;
            }
            previous = current;
            sum = sum.wrapping_add(i);
            i += 1;
        }
        sum
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn time_take() -> Result<(), i32> {
    let mut bucket = TokenBucket::new(u32::MAX, 0, 0);
    time_arm("try_take", DATASET, DATASET, &mut |steps| {
        let mut hits = 0u64;
        let mut i = 0u64;
        while i < steps {
            match bucket.try_take(1, 0) {
                Ok(()) => hits += 1,
                Err(_) => return u64::MAX,
            }
            i += 1;
        }
        hits
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn time_pair() -> Result<(), i32> {
    let mut ring = LocalSpsc::with_capacity_pow2(4);
    let expected = tri(DATASET);
    time_arm(
        "push_pop",
        DATASET.saturating_mul(2),
        expected,
        &mut |steps| {
            let mut sum = 0u64;
            let mut i = 0u64;
            while i < steps {
                if ring.push(i).is_err() {
                    return u64::MAX;
                }
                match ring.pop() {
                    Some(value) => sum = sum.wrapping_add(value),
                    None => return u64::MAX,
                }
                i += 1;
            }
            sum
        },
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn time_arm(
    name: &str,
    ops: u64,
    expected: u64,
    body: &mut dyn FnMut(u64) -> u64,
) -> Result<(), i32> {
    let mut samples = [0u64; SAMPLES];
    let mut bad = false;
    let (before, after) = honesty::measure(DATASET, WARMUP, &mut samples, &mut |steps| {
        let got = body(steps);
        if got != expected {
            bad = true;
        }
        got
    })
    .map_err(|_| {
        eprintln!("{name} measure error");
        1
    })?;
    for sample in &mut samples {
        *sample = sample.saturating_mul(1_000).div_ceil(ops.max(1));
    }
    let Some(spread) = honesty::spread(&samples, SEED, DRAWS) else {
        eprintln!("{name} spread none");
        return Err(1);
    };
    println!(
        "{name} median_ps {} p99_ps {} ci95_ps {} {}",
        spread.median_ns, spread.p99_ns, spread.ci95_low_ns, spread.ci95_high_ns
    );
    if bad {
        eprintln!("{name} checksum");
        return Err(1);
    }
    if !alloc_stable(&before, &after) {
        eprintln!(
            "{name} alloc count {} -> {} live {} -> {}",
            before[0].count(),
            after[0].count(),
            before[0].live(),
            after[0].live()
        );
        return Err(1);
    }
    if spread.p99_ns > P99_LIMIT_PS {
        eprintln!("{name} p99_ps {} over 50000", spread.p99_ns);
        return Err(1);
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn alloc_stable(before: &[TagSnap; 5], after: &[TagSnap; 5]) -> bool {
    before[0].count() == after[0].count() && before[0].live() == after[0].live()
}

fn tri(n: u64) -> u64 {
    n.saturating_mul(n.saturating_sub(1)) / 2
}
