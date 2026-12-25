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
        [_, "save", path] => save_cmd(path),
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

fn save_cmd(path: &str) -> Result<i32, i32> {
    let report = honesty::run_sample().map_err(|_| 2)?;
    write_report(path, &honesty::render(&report)).map_err(|_| 2)?;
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
        Gate::Alloc(ArmId::A) => ("regress a alloc", 1),
        Gate::Alloc(ArmId::B) => ("regress b alloc", 1),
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

#[allow(clippy::disallowed_methods)]
fn write_report(path: &str, text: &str) -> std::io::Result<()> {
    std::fs::write(path, text)
}

#[cfg(test)]
#[allow(clippy::disallowed_methods)]
fn remove_file(path: &str) -> std::io::Result<()> {
    std::fs::remove_file(path)
}

#[cfg(test)]
mod tests {
    use super::{read_to_string, remove_file, verdict, write_report};
    use yomi_bench::honesty;

    #[test]
    fn alloc_growth_prints_regress_alloc() {
        let base = honesty::parse(&counted(0)).unwrap();
        let grown = honesty::parse(&counted(1)).unwrap();
        assert_eq!(verdict(&base, &grown), ("regress a alloc", 1));
        let other = honesty::parse(&counted_b(1)).unwrap();
        assert_eq!(verdict(&base, &other), ("regress b alloc", 1));
    }

    #[test]
    fn write_report_lands_under_target() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../target/yomi-honesty-save-test.txt"
        );
        let text = counted(0);
        write_report(path, &text).unwrap();
        let got = read_to_string(path).unwrap();
        remove_file(path).unwrap();
        assert_eq!(got, text);
    }

    fn counted(after: u64) -> String {
        report(after, 0)
    }

    fn counted_b(after: u64) -> String {
        report(0, after)
    }

    fn report(a_after: u64, b_after: u64) -> String {
        format!(
            "\
yomi-honesty 1
dataset 1
warmup 1
ci_seed 1
ci_draws 1
arm a
samples 1
10
median 10
p99 10
ci95_low 10
ci95_high 10
{}
arm b
samples 1
10
median 10
p99 10
ci95_low 10
ci95_high 10
{}
",
            tags(a_after),
            tags(b_after)
        )
    }

    fn tags(after: u64) -> String {
        let delta = i128::from(after);
        format!(
            "\
ours 0 0 {after} 0 {delta} 0
scratch 0 0 0 0 0 0
storage 0 0 0 0 0 0
wire 0 0 0 0 0 0
host 0 0 0 0 0 0"
        )
    }
}
