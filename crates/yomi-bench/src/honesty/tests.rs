use super::{
    Arm, ArmId, Gate, MeasureFail, ParseFail, Protocol, ProveFail, Report, TagSnap, arm_spread,
    exceeds_tenth, gate, measure, median, parse, prove, render, retarget, run_sample, spread,
};
use crate::alloc::AllocTag;

fn flat(a: &[u64], b: &[u64]) -> Report {
    let mark = |count: u64| {
        let mut snaps = [TagSnap { count: 0, live: 0 }; 5];
        snaps[0].count = count;
        snaps[0].live = count + 1;
        snaps
    };
    Report {
        dataset: 3,
        warmup: 2,
        ci_seed: 5,
        ci_draws: 8,
        arms: [
            Arm {
                samples: a.to_vec(),
                before: mark(11),
                after: mark(13),
            },
            Arm {
                samples: b.to_vec(),
                before: mark(17),
                after: mark(19),
            },
        ],
    }
}

fn tiny() -> Report {
    let zero = [TagSnap { count: 0, live: 0 }; 5];
    let mut before = zero;
    before[3] = TagSnap { count: 2, live: 8 };
    let mut after = zero;
    after[3] = TagSnap { count: 5, live: 0 };
    Report {
        dataset: 7,
        warmup: 1,
        ci_seed: 9,
        ci_draws: 4,
        arms: [
            Arm {
                samples: vec![3, 1],
                before,
                after,
            },
            Arm {
                samples: vec![4],
                before: zero,
                after: zero,
            },
        ],
    }
}

#[test]
fn upper_median_picks_the_high_middle() {
    assert_eq!(median(&[]), None);
    assert_eq!(median(&[1, 2, 3]), Some(2));
    assert_eq!(median(&[1, 2, 3, 4]), Some(3));
    assert_eq!(median(&[4, 1, 3, 2]), Some(3));
}

#[test]
fn p99_uses_the_ceil_rank() {
    let stats = spread(&[10, 40, 20, 30, 50], 1, 1).unwrap();
    assert_eq!(stats.median_ns, 30);
    assert_eq!(stats.p99_ns, 50);
    let varied = spread(&[1, 5, 2, 9, 3, 8, 4, 7, 6], 0xF005, 256).unwrap();
    assert_eq!(varied.median_ns, 5);
    assert_eq!(varied.p99_ns, 9);
    assert!(varied.ci95_low_ns <= varied.median_ns);
    assert!(varied.median_ns <= varied.ci95_high_ns);
}

#[test]
fn constant_samples_collapse_the_interval() {
    let stats = spread(&[8, 8, 8, 8], 0xF005, 64).unwrap();
    assert_eq!(stats.median_ns, 8);
    assert_eq!(stats.p99_ns, 8);
    assert_eq!(stats.ci95_low_ns, 8);
    assert_eq!(stats.ci95_high_ns, 8);
    assert_eq!(spread(&[8, 8, 8, 8], 0, 64), None);
    assert_eq!(spread(&[8, 8, 8, 8], 0xF005, 0), None);
    assert_eq!(spread(&[], 1, 1), None);
}

#[test]
fn tenth_holds_on_1100_and_regresses_on_1101() {
    assert!(!exceeds_tenth(1000, 1100));
    assert!(exceeds_tenth(1000, 1101));
    let base = flat(&[1000], &[1000]);
    assert_eq!(gate(&base, &base), Gate::Hold);
    assert_eq!(gate(&base, &retarget(&base, ArmId::A, 1100)), Gate::Hold);
    assert_eq!(
        gate(&base, &retarget(&base, ArmId::A, 1101)),
        Gate::Regress(ArmId::A)
    );
}

#[test]
fn alloc_growth_is_alloc_and_a_drop_holds() {
    let base = flat(&[1000], &[1000]);
    let mut grown = base.clone();
    grown.arms[0].after[0].count += 1;
    assert_eq!(gate(&base, &grown), Gate::Alloc(ArmId::A));
    let mut other = base.clone();
    other.arms[1].after[0].live += 1;
    assert_eq!(gate(&base, &other), Gate::Alloc(ArmId::B));
    let mut both = base.clone();
    both.arms[0].after[0].count += 1;
    both.arms[1].after[0].count += 1;
    assert_eq!(gate(&base, &both), Gate::Alloc(ArmId::A));
    let mut shrunk = base.clone();
    shrunk.arms[0].after[0].count -= 1;
    assert_eq!(gate(&base, &shrunk), Gate::Hold);
    let mut slower = retarget(&base, ArmId::A, 1101);
    slower.arms[0].after[0].count += 1;
    assert_eq!(gate(&base, &slower), Gate::Regress(ArmId::A));
}

#[test]
fn retarget_b_regresses_only_b() {
    let base = flat(&[1000], &[1000]);
    let next = retarget(&base, ArmId::B, 1101);
    assert_eq!(gate(&base, &next), Gate::Regress(ArmId::B));
    assert_eq!(next.arms[0].samples, base.arms[0].samples);
    assert_eq!(next.arms[1].samples, vec![1101]);
    assert_eq!(next.arms[0].before, base.arms[0].before);
    assert_eq!(next.arms[1].after, base.arms[1].after);
    let both = retarget(&retarget(&base, ArmId::A, 1101), ArmId::B, 1101);
    assert_eq!(gate(&base, &both), Gate::Regress(ArmId::A));
}

#[test]
fn empty_samples_are_protocol() {
    let base = flat(&[], &[1000]);
    let cand = flat(&[], &[2000]);
    assert_eq!(gate(&base, &cand), Gate::Protocol(Protocol::Samples));
    let measured = flat(&[1000], &[1000]);
    let mut hole = measured.clone();
    hole.arms[1].samples.clear();
    assert_eq!(gate(&hole, &hole), Gate::Protocol(Protocol::Samples));
}

#[test]
fn dataset_mismatch_is_protocol_not_regress() {
    let base = flat(&[1000, 1000], &[1000, 1000]);
    let mut slower = retarget(&base, ArmId::A, 2000);
    slower.dataset = base.dataset + 1;
    slower.warmup = base.warmup + 1;
    assert_eq!(gate(&base, &slower), Gate::Protocol(Protocol::Dataset));

    let mut warm = retarget(&base, ArmId::B, 2000);
    warm.warmup = base.warmup + 1;
    assert_eq!(gate(&base, &warm), Gate::Protocol(Protocol::Warmup));

    let mut short = base.clone();
    short.arms[1].samples.pop();
    assert_eq!(gate(&base, &short), Gate::Protocol(Protocol::Samples));

    let mut seeded = base.clone();
    seeded.ci_seed += 1;
    seeded.ci_draws += 1;
    assert_eq!(gate(&base, &seeded), Gate::Protocol(Protocol::Seed));

    let mut draws = base.clone();
    draws.ci_draws += 1;
    assert_eq!(gate(&base, &draws), Gate::Protocol(Protocol::Draws));
}

#[test]
fn render_prints_spread_and_tag_deltas() {
    let report = tiny();
    let text = render(&report);
    assert!(text.starts_with(
        "\
yomi-honesty 1
dataset 7
warmup 1
ci_seed 9
ci_draws 4
arm a
samples 2
3
1
"
    ));
    for arm in [ArmId::A, ArmId::B] {
        let stats = arm_spread(&report, arm).unwrap();
        for line in [
            format!("median {}", stats.median_ns),
            format!("p99 {}", stats.p99_ns),
            format!("ci95_low {}", stats.ci95_low_ns),
            format!("ci95_high {}", stats.ci95_high_ns),
        ] {
            assert!(text.contains(&format!("{line}\n")), "{line}");
        }
    }
    let wire = "wire 2 8 5 0 3 -8\n";
    assert!(text.contains(wire));
    assert!(text.contains("ours 0 0 0 0 0 0\n"));
    assert_eq!(parse(&text).unwrap(), report);
    assert_eq!(render(&parse(&text).unwrap()), text);
    let lied_median = text.replacen(
        &format!(
            "median {}\n",
            arm_spread(&report, ArmId::A).unwrap().median_ns
        ),
        "median 0\n",
        1,
    );
    assert_eq!(parse(&lied_median).unwrap_err(), ParseFail::Stats);
    let lied_delta = text.replacen(wire, "wire 2 8 5 0 9 -8\n", 1);
    assert_eq!(parse(&lied_delta).unwrap_err(), ParseFail::Stats);
}

#[test]
fn sample_count_above_the_cap_is_short() {
    let head = "\
yomi-honesty 1
dataset 1
warmup 1
ci_seed 1
ci_draws 1
arm a
samples ";
    assert_eq!(
        parse(&format!("{head}{}\n", u64::MAX)).unwrap_err(),
        ParseFail::Short
    );
    assert_eq!(
        parse(&format!("{head}{}\n", super::MAX_SAMPLES + 1)).unwrap_err(),
        ParseFail::Short
    );
    assert!(parse(&constant_report(super::MAX_SAMPLES)).is_ok());
}

fn constant_report(count: usize) -> String {
    let mut text = format!(
        "\
yomi-honesty 1
dataset 1
warmup 1
ci_seed 1
ci_draws 1
arm a
samples {count}
"
    );
    for _ in 0..count {
        text.push_str("8\n");
    }
    text.push_str(CONSTANT_TAIL);
    text
}

const CONSTANT_TAIL: &str = "\
median 8
p99 8
ci95_low 8
ci95_high 8
ours 0 0 0 0 0 0
scratch 0 0 0 0 0 0
storage 0 0 0 0 0 0
wire 0 0 0 0 0 0
host 0 0 0 0 0 0
arm b
samples 1
8
median 8
p99 8
ci95_low 8
ci95_high 8
ours 0 0 0 0 0 0
scratch 0 0 0 0 0 0
storage 0 0 0 0 0 0
wire 0 0 0 0 0 0
host 0 0 0 0 0 0
";

#[test]
fn bad_version_fails_parse() {
    assert_eq!(parse("yomi-honesty 2\n").unwrap_err(), ParseFail::Version);
    assert_eq!(parse("nope\n").unwrap_err(), ParseFail::Version);
}

#[test]
fn zero_sample_count_fails_parse() {
    let text = "\
yomi-honesty 1
dataset 1
warmup 1
ci_seed 1
ci_draws 1
arm a
samples 0
ours 0 0 0 0
";
    assert_eq!(parse(text).unwrap_err(), ParseFail::Short);
}

#[test]
fn short_sample_list_fails_parse() {
    let text = "\
yomi-honesty 1
dataset 1
warmup 1
ci_seed 1
ci_draws 1
arm a
samples 2
10
ours 0 0 0 0
";
    assert_eq!(parse(text).unwrap_err(), ParseFail::Short);
}

#[test]
fn zero_seed_zero_draws_and_unknown_key_fail_parse() {
    let text = render(&tiny());
    let seeded = text.replacen("ci_seed 9\n", "ci_seed 0\n", 1);
    assert_eq!(parse(&seeded).unwrap_err(), ParseFail::Seed);
    let draws = text.replacen("ci_draws 4\n", "ci_draws 0\n", 1);
    assert_eq!(parse(&draws).unwrap_err(), ParseFail::Draws);
    let key = text.replacen("scratch ", "nope ", 1);
    assert_eq!(parse(&key).unwrap_err(), ParseFail::Key);
}

#[test]
fn measure_rejects_an_empty_buffer() {
    let mut samples = [];
    assert_eq!(
        measure(1, 0, &mut samples, &mut |_| 0).unwrap_err(),
        MeasureFail::Empty
    );
}

#[test]
fn measure_counts_timed_wire_boxes_and_restores_live_bytes() {
    let mut samples = [0u64; 4];
    let (before, after) = measure(1, 3, &mut samples, &mut |_| {
        AllocTag::Wire.with(|| {
            let boxed = Box::new(1u32);
            drop(boxed);
        });
        1
    })
    .unwrap();
    let wire = usize::from(AllocTag::Wire as u8);
    assert_eq!(after[wire].count, before[wire].count + samples.len() as u64);
    assert_eq!(after[wire].live, before[wire].live);
}

#[test]
fn prove_accepts_flat_samples() {
    let report = flat(&[1000, 1000, 1000, 1000], &[1000, 1000, 1000, 1000]);
    assert_eq!(prove(&report), Ok(()));
}

#[test]
fn prove_rejects_a_zero_median() {
    let report = flat(&[0, 0, 0, 0], &[1000, 1000, 1000, 1000]);
    assert_eq!(prove(&report), Err(ProveFail::Median));
}

#[test]
fn run_sample_medians_are_positive_and_counts_stay_flat() {
    let report = run_sample().unwrap();
    assert_eq!(report.dataset, 8000);
    assert_eq!(report.warmup, 4);
    assert_eq!(report.ci_seed, 0xF005);
    assert_eq!(report.ci_draws, 256);
    assert_eq!(report.arms[0].samples.len(), 32);
    assert_eq!(report.arms[1].samples.len(), 32);
    for arm in &report.arms {
        let stats = spread(&arm.samples, report.ci_seed, report.ci_draws).unwrap();
        assert!(stats.median_ns > 0);
        assert!(stats.p99_ns >= stats.median_ns);
        assert!(stats.ci95_low_ns <= stats.median_ns);
        assert!(stats.median_ns <= stats.ci95_high_ns);
        for tag in 0..5 {
            assert_eq!(arm.after[tag].count, arm.before[tag].count);
        }
    }
    assert_eq!(prove(&report), Ok(()));
}
