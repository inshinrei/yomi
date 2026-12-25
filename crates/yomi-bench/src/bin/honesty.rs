use yomi_bench::honesty::{self, ArmId, Gate, Protocol};

fn main() {
    let code = match dispatch() {
        Ok(code) | Err(code) => code,
    };
    std::process::exit(code);
}

fn dispatch() -> Result<i32, i32> {
    let args = args();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        [_, "run"] => run_cmd(),
        [_, "compare", base, cand] => compare_cmd(base, cand),
        [_, "prove"] => prove_cmd(),
        _ => Err(2),
    }
}

fn run_cmd() -> Result<i32, i32> {
    let report = honesty::run_sample().map_err(|_| 2)?;
    print!("{}", honesty::render(&report));
    Ok(0)
}

fn prove_cmd() -> Result<i32, i32> {
    let report = honesty::run_sample().map_err(|_| 2)?;
    if let Err(fail) = honesty::prove(&report) {
        eprintln!("{fail:?}");
        return Err(2);
    }
    print!("{}", honesty::render(&report));
    Ok(0)
}

fn compare_cmd(base_path: &str, cand_path: &str) -> Result<i32, i32> {
    let base = read_report(base_path)?;
    let cand = read_report(cand_path)?;
    let (word, code) = verdict(&base, &cand);
    println!("{word}");
    Ok(code)
}

fn verdict(base: &honesty::Report, cand: &honesty::Report) -> (&'static str, i32) {
    match honesty::gate(base, cand) {
        Gate::Hold => ("hold", 0),
        Gate::Regress(ArmId::A) => ("regress a", 1),
        Gate::Regress(ArmId::B) => ("regress b", 1),
        Gate::Protocol(Protocol::Dataset) => ("protocol dataset", 2),
        Gate::Protocol(Protocol::Warmup) => ("protocol warmup", 2),
        Gate::Protocol(Protocol::Samples) => ("protocol samples", 2),
        Gate::Protocol(Protocol::Seed) => ("protocol seed", 2),
        Gate::Protocol(Protocol::Draws) => ("protocol draws", 2),
    }
}

fn read_report(path: &str) -> Result<honesty::Report, i32> {
    let text = read_to_string(path).map_err(|_| 2)?;
    honesty::parse(&text).map_err(|_| 2)
}

#[allow(clippy::disallowed_methods)]
fn args() -> Vec<String> {
    std::env::args().collect()
}

#[allow(clippy::disallowed_methods)]
fn read_to_string(path: &str) -> std::io::Result<String> {
    std::fs::read_to_string(path)
}
