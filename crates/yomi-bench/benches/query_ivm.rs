fn main() {
    std::process::exit(run());
}

#[cfg(any(target_arch = "wasm32", miri))]
fn run() -> i32 {
    0
}

#[cfg(not(any(target_arch = "wasm32", miri)))]
fn run() -> i32 {
    match run_inline() {
        Ok(()) => 0,
        Err(code) => code,
    }
}

#[cfg(not(any(target_arch = "wasm32", miri)))]
fn run_inline() -> Result<(), i32> {
    use yomi_bench::query_ivm::{self, Mix};

    // Criterion is not on the crate allowlist. This bench uses the same
    // honesty harness as B3: warmup, sample count, median, p99, and 95% CI.
    for rows in [40u64, 200, 5_000] {
        for mix in [Mix::Realistic, Mix::AllDirty] {
            let report = query_ivm::run_size(rows, mix)?;
            let a = query_ivm::spread_of(&report.a.samples).ok_or(1)?;
            let b = query_ivm::spread_of(&report.b.samples).ok_or(1)?;
            println!(
                "query_ivm rows {rows} mix {} A median_ns {} p99_ns {} ci95 {} {} B median_ns {} p99_ns {} ci95 {} {}",
                mix.name(),
                a.median_ns,
                a.p99_ns,
                a.ci95_low_ns,
                a.ci95_high_ns,
                b.median_ns,
                b.p99_ns,
                b.ci95_low_ns,
                b.ci95_high_ns
            );
        }
    }
    yomi_bench::query_ivm_patch::run_patch_cap()?;
    Ok(())
}
