#![cfg_attr(target_arch = "wasm32", allow(dead_code, unused_imports))]

use std::hint::black_box;

use yomi_bench::honesty::{self, TagSnap};
use yomi_id::{BindOutcome, CodecCap, EntityKind, IdMap, LocalId, RemoteId};

const DATASET: u64 = 4096;
const WARMUP: u16 = 4;
const SAMPLES: usize = 32;
const SEED: u64 = 0xF005;
const DRAWS: u16 = 256;
const P99_LIMIT_PS: u64 = 40_000;
const P99_FLOOR_PS: u64 = 1_000;
const REMOTE: i64 = 7;
const TEXT: &str = "qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqq";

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
    let codec = CodecCap::new();
    let mut map = IdMap::new();
    let kind = EntityKind(1);
    let local = map.mint_local::<()>(kind);
    let remote = codec.remote_i64::<()>(REMOTE);
    if !bound(&codec, &mut map, kind, local, remote) {
        eprintln!("hit setup");
        return Err(1);
    }
    let mut samples = [0u64; SAMPLES];
    let mut bad = false;
    gate("hit", &mut samples, |steps| {
        let mut sum = 0u64;
        let mut index = 0u64;
        while index < steps {
            let got = map.require_remote(&codec, kind, black_box(local));
            let value = match got {
                Ok(remote) => codec.i64(&remote).unwrap_or(-1),
                Err(_) => -1,
            };
            if value != REMOTE {
                bad = true;
            }
            sum = sum.wrapping_add(black_box(value) as u64);
            index += 1;
        }
        sum
    })?;
    if bad || map.len() != 1 {
        eprintln!("hit checksum");
        return Err(1);
    }
    let text_local = map.mint_local::<()>(kind);
    let text_remote = match codec.remote_text::<()>(TEXT) {
        Ok(remote) => remote,
        Err(_) => {
            eprintln!("text setup");
            return Err(1);
        }
    };
    if !bound(&codec, &mut map, kind, text_local, text_remote) {
        eprintln!("text setup");
        return Err(1);
    }
    let mut text_bad = false;
    gate("text", &mut samples, |steps| {
        let mut sum = 0u64;
        let mut index = 0u64;
        while index < steps {
            let got = map.require_remote(&codec, kind, black_box(text_local));
            let value = match got {
                Ok(remote) => match codec.text(&remote) {
                    Some(text) if text == TEXT => text.len() as i64,
                    _ => -1,
                },
                Err(_) => -1,
            };
            if value < 0 {
                text_bad = true;
            }
            sum = sum.wrapping_add(black_box(value) as u64);
            index += 1;
        }
        sum
    })?;
    if text_bad || map.len() != 2 {
        eprintln!("text checksum");
        return Err(1);
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn bound(
    codec: &CodecCap,
    map: &mut IdMap,
    kind: EntityKind,
    local: LocalId<()>,
    remote: RemoteId<()>,
) -> bool {
    matches!(
        map.bind_or_collapse(codec, kind, local, remote, |id, _| id),
        BindOutcome::Existing(id) if id == local
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn gate(label: &str, samples: &mut [u64], mut body: impl FnMut(u64) -> u64) -> Result<(), i32> {
    let (before, after) = honesty::measure(DATASET, WARMUP, samples, &mut body).map_err(|_| {
        eprintln!("{label} measure error");
        1
    })?;
    for sample in samples.iter_mut() {
        *sample = sample.saturating_mul(1_000).div_ceil(DATASET);
    }
    let Some(spread) = honesty::spread(samples, SEED, DRAWS) else {
        eprintln!("{label} spread none");
        return Err(1);
    };
    println!(
        "{label} median_ps {} p99_ps {} ci95_ps {} {}",
        spread.median_ns, spread.p99_ns, spread.ci95_low_ns, spread.ci95_high_ns
    );
    if !alloc_stable(&before, &after) {
        eprintln!(
            "{label} alloc count {} -> {} live {} -> {}",
            before[0].count(),
            after[0].count(),
            before[0].live(),
            after[0].live()
        );
        return Err(1);
    }
    if spread.p99_ns < P99_FLOOR_PS {
        eprintln!("{label} p99_ps {} under {P99_FLOOR_PS}", spread.p99_ns);
        return Err(1);
    }
    if spread.p99_ns > P99_LIMIT_PS {
        eprintln!("{label} p99_ps {} over {P99_LIMIT_PS}", spread.p99_ns);
        return Err(1);
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn alloc_stable(before: &[TagSnap; 5], after: &[TagSnap; 5]) -> bool {
    before[0].count() == after[0].count() && before[0].live() == after[0].live()
}
