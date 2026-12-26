#![cfg_attr(target_arch = "wasm32", allow(dead_code, unused_imports))]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

const CAP: usize = 1024;
const ITEMS: u64 = 65536;
const SUM: u64 = (ITEMS - 1) * ITEMS / 2;
const LIMIT: u64 = ITEMS * 1000;
const SAMPLES: usize = 32;
const SEED: u64 = 0xF005;
const DRAWS: u16 = 256;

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

struct Ctrl {
    phase: AtomicU64,
    batch: AtomicU64,
    done: AtomicU64,
    retries: AtomicU64,
    sum: AtomicU64,
    abort: AtomicBool,
    stop: AtomicBool,
}

impl Ctrl {
    fn new() -> Self {
        Self {
            phase: AtomicU64::new(0),
            batch: AtomicU64::new(1),
            done: AtomicU64::new(0),
            retries: AtomicU64::new(0),
            sum: AtomicU64::new(0),
            abort: AtomicBool::new(false),
            stop: AtomicBool::new(false),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn native() -> Result<(), i32> {
    let rtrb_ctrl = Arc::new(Ctrl::new());
    let yring_ctrl = Arc::new(Ctrl::new());
    let (mut rtrb_prod, rtrb_cons) = rtrb::RingBuffer::new(CAP);
    let (mut yring_prod, yring_cons) = yring::spsc(CAP);
    let rtrb_thread = spawn({
        let ctrl = Arc::clone(&rtrb_ctrl);
        move || consume_rtrb(rtrb_cons, ctrl)
    });
    let yring_thread = spawn({
        let ctrl = Arc::clone(&yring_ctrl);
        move || consume_yring(yring_cons, ctrl)
    });
    let result = workloads(&mut rtrb_prod, &rtrb_ctrl, &mut yring_prod, &yring_ctrl);
    rtrb_ctrl.stop.store(true, Ordering::Release);
    yring_ctrl.stop.store(true, Ordering::Release);
    let rtrb_join = join(rtrb_thread);
    let yring_join = join(yring_thread);
    result?;
    rtrb_join?;
    yring_join?;
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn workloads(
    rtrb_prod: &mut rtrb::Producer<u64>,
    rtrb_ctrl: &Ctrl,
    yring_prod: &mut yring::Producer<u64>,
    yring_ctrl: &Ctrl,
) -> Result<(), i32> {
    for batch in [1u64, 64] {
        if push_rtrb(rtrb_prod, rtrb_ctrl, batch) != SUM {
            eprintln!("rtrb batch {batch} warmup checksum");
            return Err(1);
        }
        if push_yring(yring_prod, yring_ctrl, batch) != SUM {
            eprintln!("yring batch {batch} warmup checksum");
            return Err(1);
        }
        let mut rtrb_samples = [0u64; SAMPLES];
        let mut yring_samples = [0u64; SAMPLES];
        let mut slot = 0;
        while slot < SAMPLES {
            rtrb_samples[slot] = one_sample(&mut |_: u64| push_rtrb(rtrb_prod, rtrb_ctrl, batch))?;
            yring_samples[slot] =
                one_sample(&mut |_: u64| push_yring(yring_prod, yring_ctrl, batch))?;
            slot += 1;
        }
        report(&format!("rtrb batch {batch}"), &rtrb_samples)?;
        report(&format!("yring batch {batch}"), &yring_samples)?;
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn one_sample(body: &mut dyn FnMut(u64) -> u64) -> Result<u64, i32> {
    let mut sample = [0u64; 1];
    let mut got = 0u64;
    yomi_bench::honesty::measure(ITEMS, 0, &mut sample, &mut |steps| {
        got = body(steps);
        got
    })
    .map_err(|_| {
        eprintln!("measure error");
        1
    })?;
    if got != SUM {
        eprintln!("checksum");
        return Err(1);
    }
    Ok(sample[0])
}

#[cfg(not(target_arch = "wasm32"))]
fn report(name: &str, samples: &[u64; SAMPLES]) -> Result<(), i32> {
    let mut per_item = *samples;
    for sample in &mut per_item {
        *sample = sample.saturating_mul(1_000).div_ceil(ITEMS.max(1));
    }
    let Some(spread) = yomi_bench::honesty::spread(&per_item, SEED, DRAWS) else {
        eprintln!("{name} spread none");
        return Err(1);
    };
    println!(
        "{name} median_ps {} p99_ps {} ci95_ps {} {}",
        spread.median_ns, spread.p99_ns, spread.ci95_low_ns, spread.ci95_high_ns
    );
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn push_rtrb(producer: &mut rtrb::Producer<u64>, ctrl: &Ctrl, batch: u64) -> u64 {
    begin(ctrl, batch);
    if batch <= 1 {
        return push_rtrb_one(producer, ctrl);
    }
    let width = usize::try_from(batch).unwrap_or(64).min(64);
    let mut sent = 0u64;
    let mut retries = 0u64;
    let mut buf = [0u64; 64];
    while sent < ITEMS {
        let n = ((ITEMS - sent) as usize).min(width);
        let mut i = 0usize;
        while i < n {
            buf[i] = sent + i as u64;
            i += 1;
        }
        let (pushed, _) = producer.push_partial_slice(&buf[..n]);
        if pushed.is_empty() {
            retries += 1;
            if retries > LIMIT {
                ctrl.abort.store(true, Ordering::Release);
                return finish(ctrl, retries);
            }
            std::hint::spin_loop();
        } else {
            sent += pushed.len() as u64;
        }
    }
    finish(ctrl, retries)
}

#[cfg(not(target_arch = "wasm32"))]
fn push_rtrb_one(producer: &mut rtrb::Producer<u64>, ctrl: &Ctrl) -> u64 {
    let mut sent = 0u64;
    let mut retries = 0u64;
    while sent < ITEMS {
        match producer.push(sent) {
            Ok(()) => sent += 1,
            Err(rtrb::PushError::Full(_)) => {
                retries += 1;
                if retries > LIMIT {
                    ctrl.abort.store(true, Ordering::Release);
                    return finish(ctrl, retries);
                }
                std::hint::spin_loop();
            }
        }
    }
    finish(ctrl, retries)
}

#[cfg(not(target_arch = "wasm32"))]
fn push_yring(producer: &mut yring::Producer<u64>, ctrl: &Ctrl, batch: u64) -> u64 {
    begin(ctrl, batch);
    let mut sent = 0u64;
    let mut retries = 0u64;
    let mut pending = 0u64;
    while sent < ITEMS {
        match producer.push(sent) {
            Ok(()) => {
                sent += 1;
                pending += 1;
                if pending == batch {
                    producer.flush();
                    pending = 0;
                }
            }
            Err(_) => {
                // Unflushed pushes occupy slots the consumer cannot see.
                producer.flush();
                pending = 0;
                retries += 1;
                if retries > LIMIT {
                    ctrl.abort.store(true, Ordering::Release);
                    return finish(ctrl, retries);
                }
                std::hint::spin_loop();
            }
        }
    }
    if pending > 0 {
        producer.flush();
    }
    finish(ctrl, retries)
}

#[cfg(not(target_arch = "wasm32"))]
fn begin(ctrl: &Ctrl, batch: u64) {
    ctrl.abort.store(false, Ordering::Relaxed);
    ctrl.retries.store(0, Ordering::Relaxed);
    ctrl.sum.store(0, Ordering::Relaxed);
    ctrl.done.store(0, Ordering::Release);
    ctrl.batch.store(batch, Ordering::Release);
    ctrl.phase.fetch_add(1, Ordering::Release);
}

#[cfg(not(target_arch = "wasm32"))]
fn finish(ctrl: &Ctrl, local_retries: u64) -> u64 {
    ctrl.retries.fetch_add(local_retries, Ordering::Relaxed);
    while ctrl.done.load(Ordering::Acquire) == 0 {
        std::hint::spin_loop();
    }
    let retries = ctrl.retries.load(Ordering::Relaxed);
    if ctrl.abort.load(Ordering::Acquire) || retries > LIMIT {
        return u64::MAX;
    }
    ctrl.sum.load(Ordering::Acquire)
}

#[cfg(not(target_arch = "wasm32"))]
fn consume_rtrb(mut consumer: rtrb::Consumer<u64>, ctrl: Arc<Ctrl>) {
    let mut seen = 0u64;
    while !ctrl.stop.load(Ordering::Acquire) {
        let phase = ctrl.phase.load(Ordering::Acquire);
        if phase == seen {
            std::hint::spin_loop();
            continue;
        }
        seen = phase;
        let batch = batch_of(&ctrl);
        let (sum, bad, retries) = rtrb_sample(&mut consumer, &ctrl, batch);
        publish(&ctrl, sum, bad, retries);
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn rtrb_sample(consumer: &mut rtrb::Consumer<u64>, ctrl: &Ctrl, batch: usize) -> (u64, bool, u64) {
    if batch > 1 {
        return rtrb_sample_slice(consumer, ctrl, batch.min(64));
    }
    rtrb_sample_one(consumer, ctrl, batch)
}

#[cfg(not(target_arch = "wasm32"))]
fn rtrb_sample_one(
    consumer: &mut rtrb::Consumer<u64>,
    ctrl: &Ctrl,
    batch: usize,
) -> (u64, bool, u64) {
    let mut expect = 0u64;
    let mut sum = 0u64;
    let mut retries = 0u64;
    let mut bad = false;
    while expect < ITEMS {
        if ctrl.abort.load(Ordering::Acquire) {
            bad = true;
            break;
        }
        let mut got = 0usize;
        while got < batch && expect < ITEMS {
            match consumer.pop() {
                Ok(value) => {
                    if value != expect {
                        bad = true;
                    }
                    sum = sum.wrapping_add(value);
                    expect += 1;
                    got += 1;
                }
                Err(rtrb::PopError::Empty) => break,
            }
        }
        if expect == ITEMS {
            break;
        }
        if got == 0 {
            retries += 1;
            if retries > LIMIT {
                bad = true;
                break;
            }
            std::hint::spin_loop();
        }
    }
    (sum, bad, retries)
}

#[cfg(not(target_arch = "wasm32"))]
fn rtrb_sample_slice(
    consumer: &mut rtrb::Consumer<u64>,
    ctrl: &Ctrl,
    width: usize,
) -> (u64, bool, u64) {
    let mut expect = 0u64;
    let mut sum = 0u64;
    let mut retries = 0u64;
    let mut bad = false;
    let mut buf = [0u64; 64];
    while expect < ITEMS {
        if ctrl.abort.load(Ordering::Acquire) {
            bad = true;
            break;
        }
        let room = ((ITEMS - expect) as usize).min(width);
        let (filled, _) = consumer.pop_partial_slice(&mut buf[..room]);
        if filled.is_empty() {
            retries += 1;
            if retries > LIMIT {
                bad = true;
                break;
            }
            std::hint::spin_loop();
            continue;
        }
        for value in filled.iter().copied() {
            if value != expect {
                bad = true;
            }
            sum = sum.wrapping_add(value);
            expect += 1;
        }
    }
    (sum, bad, retries)
}

#[cfg(not(target_arch = "wasm32"))]
fn consume_yring(mut consumer: yring::Consumer<u64>, ctrl: Arc<Ctrl>) {
    let mut seen = 0u64;
    while !ctrl.stop.load(Ordering::Acquire) {
        let phase = ctrl.phase.load(Ordering::Acquire);
        if phase == seen {
            std::hint::spin_loop();
            continue;
        }
        seen = phase;
        let batch = batch_of(&ctrl);
        let (sum, bad, retries) = yring_sample(&mut consumer, &ctrl, batch);
        publish(&ctrl, sum, bad, retries);
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn yring_sample(
    consumer: &mut yring::Consumer<u64>,
    ctrl: &Ctrl,
    batch: usize,
) -> (u64, bool, u64) {
    let mut expect = 0u64;
    let mut sum = 0u64;
    let mut retries = 0u64;
    let mut bad = false;
    while expect < ITEMS {
        if ctrl.abort.load(Ordering::Acquire) {
            bad = true;
            break;
        }
        consumer.prefetch();
        let mut got = 0usize;
        while got < batch && expect < ITEMS {
            match consumer.pop() {
                Some(value) => {
                    if value != expect {
                        bad = true;
                    }
                    sum = sum.wrapping_add(value);
                    expect += 1;
                    got += 1;
                }
                None => break,
            }
        }
        if got > 0 {
            consumer.release();
        }
        if expect == ITEMS {
            break;
        }
        if got == 0 {
            retries += 1;
            if retries > LIMIT {
                bad = true;
                break;
            }
            std::hint::spin_loop();
        }
    }
    (sum, bad, retries)
}

fn publish(ctrl: &Ctrl, sum: u64, bad: bool, retries: u64) {
    ctrl.retries.fetch_add(retries, Ordering::Relaxed);
    ctrl.sum.store(sum, Ordering::Release);
    if bad {
        ctrl.abort.store(true, Ordering::Release);
    }
    ctrl.done.store(1, Ordering::Release);
}

fn batch_of(ctrl: &Ctrl) -> usize {
    usize::try_from(ctrl.batch.load(Ordering::Acquire)).unwrap_or(1)
}

#[allow(clippy::disallowed_methods)]
fn spawn(body: impl FnOnce() + Send + 'static) -> std::thread::JoinHandle<()> {
    std::thread::spawn(body)
}

fn join(handle: std::thread::JoinHandle<()>) -> Result<(), i32> {
    match handle.join() {
        Ok(()) => Ok(()),
        Err(_) => Err(1),
    }
}
