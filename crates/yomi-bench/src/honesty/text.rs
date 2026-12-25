use super::{Arm, Report, TagSnap};

const TAGS: [&str; 5] = ["ours", "scratch", "storage", "wire", "host"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParseFail {
    Version,
    Short,
    Seed,
    Draws,
    Key,
    Token,
    Stats,
    End,
}

struct Lines<'a> {
    inner: std::str::Lines<'a>,
}

impl<'a> Lines<'a> {
    fn next(&mut self) -> Result<&'a str, ParseFail> {
        self.inner.next().ok_or(ParseFail::End)
    }
}

pub fn render(report: &Report) -> String {
    let mut out = String::new();
    push_line(&mut out, "yomi-honesty 1");
    push_line(&mut out, &format!("dataset {}", report.dataset));
    push_line(&mut out, &format!("warmup {}", report.warmup));
    push_line(&mut out, &format!("ci_seed {}", report.ci_seed));
    push_line(&mut out, &format!("ci_draws {}", report.ci_draws));
    render_arm(
        &mut out,
        "a",
        &report.arms[0],
        report.ci_seed,
        report.ci_draws,
    );
    render_arm(
        &mut out,
        "b",
        &report.arms[1],
        report.ci_seed,
        report.ci_draws,
    );
    out
}

pub fn parse(text: &str) -> Result<Report, ParseFail> {
    let mut lines = Lines {
        inner: text.lines(),
    };
    let version = lines.next()?;
    if version != "yomi-honesty 1" {
        return Err(ParseFail::Version);
    }
    let dataset = expect_u64(&mut lines, "dataset")?;
    let warmup = expect_u16(&mut lines, "warmup")?;
    let ci_seed = expect_u64(&mut lines, "ci_seed")?;
    if ci_seed == 0 {
        return Err(ParseFail::Seed);
    }
    let ci_draws = expect_u16(&mut lines, "ci_draws")?;
    if ci_draws == 0 {
        return Err(ParseFail::Draws);
    }
    expect_exact(&mut lines, "arm a")?;
    let arm_a = parse_arm(&mut lines, ci_seed, ci_draws)?;
    expect_exact(&mut lines, "arm b")?;
    let arm_b = parse_arm(&mut lines, ci_seed, ci_draws)?;
    if lines.inner.next().is_some() {
        return Err(ParseFail::Key);
    }
    Ok(Report {
        dataset,
        warmup,
        ci_seed,
        ci_draws,
        arms: [arm_a, arm_b],
    })
}

fn render_arm(out: &mut String, name: &str, arm: &Arm, seed: u64, draws: u16) {
    push_line(out, &format!("arm {name}"));
    push_line(out, &format!("samples {}", arm.samples.len()));
    for sample in &arm.samples {
        push_line(out, &format!("{sample}"));
    }
    if let Some(stats) = super::spread(&arm.samples, seed, draws) {
        push_line(out, &format!("median {}", stats.median_ns));
        push_line(out, &format!("p99 {}", stats.p99_ns));
        push_line(out, &format!("ci95_low {}", stats.ci95_low_ns));
        push_line(out, &format!("ci95_high {}", stats.ci95_high_ns));
    }
    for (index, tag) in TAGS.iter().enumerate() {
        let before = &arm.before[index];
        let after = &arm.after[index];
        let count_delta = super::tag_delta(before.count, after.count);
        let live_delta = super::tag_delta(before.live, after.live);
        push_line(
            out,
            &format!(
                "{tag} {} {} {} {} {count_delta} {live_delta}",
                before.count, before.live, after.count, after.live
            ),
        );
    }
}

fn push_line(out: &mut String, line: &str) {
    out.push_str(line);
    out.push('\n');
}

fn parse_arm(lines: &mut Lines<'_>, seed: u64, draws: u16) -> Result<Arm, ParseFail> {
    let samples = parse_samples(lines)?;
    let stats = super::spread(&samples, seed, draws).ok_or(ParseFail::Stats)?;
    expect_stat(lines, "median", stats.median_ns)?;
    expect_stat(lines, "p99", stats.p99_ns)?;
    expect_stat(lines, "ci95_low", stats.ci95_low_ns)?;
    expect_stat(lines, "ci95_high", stats.ci95_high_ns)?;
    let (before, after) = parse_tags(lines)?;
    Ok(Arm {
        samples,
        before,
        after,
    })
}

fn parse_samples(lines: &mut Lines<'_>) -> Result<Vec<u64>, ParseFail> {
    let count = parse_count(expect_value(lines, "samples")?)?;
    let mut samples = Vec::with_capacity(count);
    for _ in 0..count {
        samples.push(parse_sample_line(next_line(lines)?)?);
    }
    Ok(samples)
}

fn parse_tags(lines: &mut Lines<'_>) -> Result<([TagSnap; 5], [TagSnap; 5]), ParseFail> {
    let mut before = [TagSnap { count: 0, live: 0 }; 5];
    let mut after = [TagSnap { count: 0, live: 0 }; 5];
    for (index, name) in TAGS.iter().enumerate() {
        let line = lines.next()?;
        let mut parts = line.split_whitespace();
        let key = parts.next().ok_or(ParseFail::Key)?;
        if key != *name {
            return Err(ParseFail::Key);
        }
        let before_count = req_u64(parts.next())?;
        let before_live = req_u64(parts.next())?;
        let after_count = req_u64(parts.next())?;
        let after_live = req_u64(parts.next())?;
        let count_delta = req_i128(parts.next())?;
        let live_delta = req_i128(parts.next())?;
        if parts.next().is_some() {
            return Err(ParseFail::Token);
        }
        if count_delta != super::tag_delta(before_count, after_count)
            || live_delta != super::tag_delta(before_live, after_live)
        {
            return Err(ParseFail::Stats);
        }
        before[index] = TagSnap {
            count: before_count,
            live: before_live,
        };
        after[index] = TagSnap {
            count: after_count,
            live: after_live,
        };
    }
    Ok((before, after))
}

fn next_line<'a>(lines: &mut Lines<'a>) -> Result<&'a str, ParseFail> {
    lines.inner.next().ok_or(ParseFail::Short)
}

fn parse_sample_line(line: &str) -> Result<u64, ParseFail> {
    let mut parts = line.split_whitespace();
    let Some(token) = parts.next() else {
        return Err(ParseFail::Short);
    };
    if parts.next().is_some() {
        return Err(ParseFail::Short);
    }
    token.parse::<u64>().map_err(|_| ParseFail::Short)
}

fn expect_exact(lines: &mut Lines<'_>, expected: &str) -> Result<(), ParseFail> {
    let line = lines.next()?;
    if line != expected {
        return Err(ParseFail::Key);
    }
    Ok(())
}

fn expect_stat(lines: &mut Lines<'_>, key: &str, expected: u64) -> Result<(), ParseFail> {
    let got = expect_u64(lines, key)?;
    if got != expected {
        return Err(ParseFail::Stats);
    }
    Ok(())
}

fn expect_u64(lines: &mut Lines<'_>, key: &str) -> Result<u64, ParseFail> {
    expect_value(lines, key)?
        .parse::<u64>()
        .map_err(|_| ParseFail::Token)
}

fn expect_u16(lines: &mut Lines<'_>, key: &str) -> Result<u16, ParseFail> {
    expect_value(lines, key)?
        .parse::<u16>()
        .map_err(|_| ParseFail::Token)
}

fn expect_value<'a>(lines: &mut Lines<'a>, key: &str) -> Result<&'a str, ParseFail> {
    let line = lines.next()?;
    let mut parts = line.split_whitespace();
    let got = parts.next().ok_or(ParseFail::Key)?;
    if got != key {
        return Err(ParseFail::Key);
    }
    let value = parts.next().ok_or(ParseFail::Token)?;
    if parts.next().is_some() {
        return Err(ParseFail::Token);
    }
    Ok(value)
}

fn parse_count(text: &str) -> Result<usize, ParseFail> {
    let value = text.parse::<u64>().map_err(|_| ParseFail::Token)?;
    if value == 0 || value > super::MAX_SAMPLES as u64 {
        return Err(ParseFail::Short);
    }
    usize::try_from(value).map_err(|_| ParseFail::Short)
}

fn req_u64(token: Option<&str>) -> Result<u64, ParseFail> {
    match token {
        Some(text) => text.parse::<u64>().map_err(|_| ParseFail::Token),
        None => Err(ParseFail::Token),
    }
}

fn req_i128(token: Option<&str>) -> Result<i128, ParseFail> {
    match token {
        Some(text) => text.parse::<i128>().map_err(|_| ParseFail::Token),
        None => Err(ParseFail::Token),
    }
}
