fn main() {
    let Ok(report) = yomi_bench::honesty::run_sample() else {
        std::process::exit(2);
    };
    print!("{}", yomi_bench::honesty::render(&report));
}
