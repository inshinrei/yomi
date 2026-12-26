use yomi_bench::wasm_gate::{
    BindingVerdict, Budget, SizeVerdict, Soak, SoakProtocol, SoakVerdict, TwiggyVerdict,
    binding_gate, parse_twiggy, size_gate, soak_gate, twiggy_gate,
};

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
        [_, "size", budget, bytes] => size_cmd(budget, bytes),
        [_, "soak", events, scrolls, watermark, after] => {
            soak_cmd(events, scrolls, watermark, after)
        }
        [_, "twiggy", baseline, candidate] => twiggy_cmd(baseline, candidate),
        [_, "drift", path] => drift_cmd(path),
        _ => Err(2),
    }
}

fn size_cmd(budget: &str, bytes: &str) -> Result<i32, i32> {
    let budget = match budget {
        "core" => Budget::Core,
        "total" => Budget::Total,
        _ => return Err(2),
    };
    let len = bytes.parse::<u64>().map_err(|_| 2)?;
    let (word, code) = match size_gate(budget, len) {
        SizeVerdict::Hold => ("hold", 0),
        SizeVerdict::Over(_) => ("over", 1),
    };
    finish(word, code)
}

fn soak_cmd(events: &str, scrolls: &str, watermark: &str, after: &str) -> Result<i32, i32> {
    let sample = Soak {
        events: events.parse::<u64>().map_err(|_| 2)?,
        scrolls: scrolls.parse::<u64>().map_err(|_| 2)?,
        watermark: watermark.parse::<u64>().map_err(|_| 2)?,
        after: after.parse::<u64>().map_err(|_| 2)?,
    };
    let (word, code) = match soak_gate(sample) {
        SoakVerdict::Hold => ("hold", 0),
        SoakVerdict::Memory => ("memory", 1),
        SoakVerdict::Protocol(SoakProtocol::Events) => ("protocol events", 2),
        SoakVerdict::Protocol(SoakProtocol::Scrolls) => ("protocol scrolls", 2),
        SoakVerdict::Protocol(SoakProtocol::Watermark) => ("protocol watermark", 2),
    };
    finish(word, code)
}

fn twiggy_cmd(baseline: &str, candidate: &str) -> Result<i32, i32> {
    let base = parse_twiggy(&read_to_string(baseline)?).map_err(|_| 2)?;
    let cand = parse_twiggy(&read_to_string(candidate)?).map_err(|_| 2)?;
    let (word, code) = match twiggy_gate(&base, &cand) {
        TwiggyVerdict::Hold => ("hold".to_string(), 0),
        TwiggyVerdict::Absent(name) => (format!("absent {name}"), 1),
        TwiggyVerdict::Over(name) => (format!("over {name}"), 1),
        TwiggyVerdict::Empty => ("empty".to_string(), 1),
    };
    finish(&word, code)
}

fn drift_cmd(path: &str) -> Result<i32, i32> {
    let text = read_to_string(path)?;
    let (word, code) = match binding_gate(&text) {
        BindingVerdict::Hold => ("hold", 0),
        BindingVerdict::Drift => ("drift", 1),
    };
    finish(word, code)
}

fn finish(word: &str, code: i32) -> Result<i32, i32> {
    println!("{word}");
    if code == 0 { Ok(0) } else { Err(code) }
}

#[allow(clippy::disallowed_methods)]
fn args() -> Vec<String> {
    std::env::args().collect()
}

#[allow(clippy::disallowed_methods)]
fn read_to_string(path: &str) -> Result<String, i32> {
    std::fs::read_to_string(path).map_err(|_| 2)
}
