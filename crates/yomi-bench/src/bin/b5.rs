#![cfg_attr(target_arch = "wasm32", allow(dead_code, unused_imports))]

fn main() {
    std::process::exit(run());
}

#[cfg(any(target_arch = "wasm32", miri))]
fn run() -> i32 {
    0
}

#[cfg(not(any(target_arch = "wasm32", miri)))]
fn run() -> i32 {
    match native() {
        Ok(()) => 0,
        Err(code) => code,
    }
}

#[cfg(not(any(target_arch = "wasm32", miri)))]
fn native() -> Result<(), i32> {
    use yomi_bench::query_ivm::{self, Mix, P99_LIMIT_NS};

    let mut gate_p99 = 0u64;
    for rows in [40u64, 200, 5_000] {
        for mix in [Mix::Realistic, Mix::AllDirty] {
            let report = query_ivm::run_size(rows, mix)?;
            print_arm(rows, mix, "A-ivm", &report.a)?;
            print_arm(rows, mix, "B-requery", &report.b)?;
            println!(
                "rows {rows} mix {} interest_ns {} sql_dirty_ns {} sql_all_ns {}",
                mix.name(),
                report.interest_ns,
                report.sql_dirty_ns,
                report.sql_all_ns
            );
            print_alloc("A-ivm", &report.a);
            print_alloc("B-requery", &report.b);
            if rows == query_ivm::DATASET_GATE && matches!(mix, Mix::Realistic) {
                let spread = query_ivm::spread_of(&report.a.samples).ok_or(1)?;
                gate_p99 = spread.p99_ns;
            }
        }
    }
    yomi_bench::query_ivm_patch::run_patch_cap()?;
    println!("b5 gate p99_ns {gate_p99} limit {P99_LIMIT_NS}");
    if !cfg!(debug_assertions) && gate_p99 > P99_LIMIT_NS {
        eprintln!("b5 p99_ns {gate_p99} over {P99_LIMIT_NS}");
        return Err(3);
    }
    Ok(())
}

#[cfg(not(any(target_arch = "wasm32", miri)))]
fn print_arm(
    rows: u64,
    mix: yomi_bench::query_ivm::Mix,
    arm: &str,
    report: &yomi_bench::query_ivm::ArmReport,
) -> Result<(), i32> {
    let Some(spread) = yomi_bench::query_ivm::spread_of(&report.samples) else {
        eprintln!("{arm} spread none");
        return Err(1);
    };
    println!(
        "rows {rows} mix {} {arm} median_ns {} p99_ns {} ci95 {} {}",
        mix.name(),
        spread.median_ns,
        spread.p99_ns,
        spread.ci95_low_ns,
        spread.ci95_high_ns
    );
    Ok(())
}

#[cfg(not(any(target_arch = "wasm32", miri)))]
fn print_alloc(arm: &str, report: &yomi_bench::query_ivm::ArmReport) {
    let names = ["ours", "scratch", "storage", "wire", "host"];
    for (index, name) in names.iter().enumerate() {
        let before = report.before[index];
        let after = report.after[index];
        println!(
            "{arm} {name} count {} -> {} live {} -> {}",
            before.0, after.0, before.1, after.1
        );
    }
}
