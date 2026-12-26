use super::{
    BindingVerdict, Budget, ParseFail, SizeVerdict, Soak, SoakProtocol, SoakVerdict, TwiggyRow,
    TwiggyVerdict, binding_gate, parse_twiggy, size_gate, soak_gate, twiggy_gate,
};

fn soak(events: u64, scrolls: u64, watermark: u64, after: u64) -> Soak {
    Soak {
        events,
        scrolls,
        watermark,
        after,
    }
}

fn table(rows: &[(&str, u64)]) -> String {
    let mut text = String::from(" Shallow Bytes │ Shallow % │ Item\n");
    text.push_str("───────────────┼───────────┼───────────────────────\n");
    for (name, shallow) in rows {
        text.push_str(&format!("{shallow:>8} ┊ 1.00% ┊ {name}\n"));
    }
    let total: u64 = rows.iter().map(|(_, shallow)| *shallow).sum();
    let count = rows.len();
    text.push_str(&format!("{total:>8} ┊ 100.00% ┊ Σ [{count} Total Rows]\n"));
    text
}

fn parsed(rows: &[(&str, u64)]) -> super::TwiggyTop {
    parse_twiggy(&table(rows)).unwrap()
}

#[test]
fn core_gzip_holds_at_the_cap_and_fails_one_byte_over() {
    assert_eq!(size_gate(Budget::Core, 140 * 1024), SizeVerdict::Hold);
    assert_eq!(
        size_gate(Budget::Core, 140 * 1024 + 1),
        SizeVerdict::Over(Budget::Core)
    );
    assert_eq!(size_gate(Budget::Core, 0), SizeVerdict::Hold);
}

#[test]
fn total_gzip_is_a_different_budget() {
    assert_eq!(size_gate(Budget::Total, 450 * 1024), SizeVerdict::Hold);
    assert_eq!(
        size_gate(Budget::Total, 450 * 1024 + 1),
        SizeVerdict::Over(Budget::Total)
    );
    assert_eq!(size_gate(Budget::Total, 140 * 1024 + 1), SizeVerdict::Hold);
    assert_eq!(
        size_gate(Budget::Core, 450 * 1024),
        SizeVerdict::Over(Budget::Core)
    );
}

#[test]
fn soak_holds_on_exact_ratio_and_fails_one_byte_over() {
    let hold = soak(10_000, 50_000, 1000, 1150);
    let over = soak(10_000, 50_000, 1000, 1151);
    assert_eq!(soak_gate(hold), SoakVerdict::Hold);
    assert_eq!(soak_gate(over), SoakVerdict::Memory);
    assert_eq!(soak_gate(soak(10_000, 50_000, 7, 8)), SoakVerdict::Hold);
    assert_eq!(soak_gate(soak(10_000, 50_000, 7, 9)), SoakVerdict::Memory);
    assert_eq!(
        soak_gate(soak(10_000, 50_000, u64::MAX, u64::MAX)),
        SoakVerdict::Hold
    );
    assert_eq!(
        soak_gate(soak(10_000, 50_000, 1, u64::MAX)),
        SoakVerdict::Memory
    );
}

#[test]
fn wrong_soak_counts_are_protocol_not_memory() {
    assert_eq!(
        soak_gate(soak(9_999, 1, 0, u64::MAX)),
        SoakVerdict::Protocol(SoakProtocol::Events)
    );
    assert_eq!(
        soak_gate(soak(10_000, 49_999, 0, u64::MAX)),
        SoakVerdict::Protocol(SoakProtocol::Scrolls)
    );
    assert_eq!(
        soak_gate(soak(10_000, 50_000, 0, 0)),
        SoakVerdict::Protocol(SoakProtocol::Watermark)
    );
    assert_eq!(
        soak_gate(soak(10_000, 50_000, 0, 1)),
        SoakVerdict::Protocol(SoakProtocol::Watermark)
    );
}

#[test]
fn twiggy_parses_the_text_table_and_skips_the_total_row() {
    let text = table(&[("type[0]: () -> nil", 3), ("\"data count\" section", 8)]);
    let top = parse_twiggy(&text).unwrap();
    assert_eq!(
        top.rows(),
        &[
            TwiggyRow {
                name: "type[0]: () -> nil".to_owned(),
                shallow: 3,
            },
            TwiggyRow {
                name: "\"data count\" section".to_owned(),
                shallow: 8,
            },
        ]
    );
    let mut grown = table(&[("type[0]: () -> nil", 3), ("\"data count\" section", 8)]);
    grown.push_str("   99999 ┊ 100.00% ┊ Σ [2 Total Rows]\n");
    let candidate = parse_twiggy(&grown).unwrap();
    assert_eq!(twiggy_gate(&top, &candidate), TwiggyVerdict::Hold);
}

#[test]
fn twiggy_ratio_holds_when_smaller_or_exact_and_fails_one_byte_over() {
    let base = parsed(&[("core", 1000), ("leaf", 20)]);
    assert_eq!(
        twiggy_gate(&base, &parsed(&[("core", 999), ("leaf", 20)])),
        TwiggyVerdict::Hold
    );
    assert_eq!(
        twiggy_gate(&base, &parsed(&[("core", 1150), ("leaf", 23)])),
        TwiggyVerdict::Hold
    );
    assert_eq!(
        twiggy_gate(&base, &parsed(&[("core", 1151), ("leaf", 20)])),
        TwiggyVerdict::Over("core".to_owned())
    );
    assert_eq!(
        twiggy_gate(&base, &parsed(&[("core", 1000), ("leaf", 24)])),
        TwiggyVerdict::Over("leaf".to_owned())
    );
}

#[test]
fn twiggy_absent_name_fails_and_a_name_that_leaves_holds() {
    let base = parsed(&[("kept", 100), ("left", 80)]);
    assert_eq!(
        twiggy_gate(&base, &parsed(&[("kept", 100)])),
        TwiggyVerdict::Hold
    );
    assert_eq!(
        twiggy_gate(&base, &parsed(&[("kept", 100), ("fresh", 1)])),
        TwiggyVerdict::Absent("fresh".to_owned())
    );
    assert_eq!(parse_twiggy("").unwrap_err(), ParseFail::Empty);
    assert_eq!(
        parse_twiggy(" Shallow Bytes │ Shallow % │ Item\n").unwrap_err(),
        ParseFail::Empty
    );
    let empty = super::TwiggyTop { rows: Vec::new() };
    assert_eq!(twiggy_gate(&base, &empty), TwiggyVerdict::Empty);
    assert_eq!(twiggy_gate(&empty, &empty), TwiggyVerdict::Empty);
}

#[test]
fn twiggy_keeps_the_first_20_data_rows() {
    let mut rows = Vec::new();
    for index in 0..21 {
        rows.push((format!("sym-{index}"), 10));
    }
    let refs: Vec<(&str, u64)> = rows
        .iter()
        .map(|(name, shallow)| (name.as_str(), *shallow))
        .collect();
    let base = parsed(&refs);
    let mut candidate_rows = refs.clone();
    candidate_rows[20] = ("new-hot", 10_000);
    assert_eq!(base.rows().len(), 20);
    assert_eq!(base.rows()[19].name, "sym-19");
    assert_eq!(
        twiggy_gate(&base, &parsed(&candidate_rows)),
        TwiggyVerdict::Hold
    );
    let mut early = refs.clone();
    early[19] = ("sym-19", 12);
    assert_eq!(
        twiggy_gate(&base, &parsed(&early)),
        TwiggyVerdict::Over("sym-19".to_owned())
    );
}

#[test]
fn twiggy_rejects_a_broken_row_and_a_duplicate_name() {
    assert_eq!(parse_twiggy("not a table\n").unwrap_err(), ParseFail::Row);
    assert_eq!(
        parse_twiggy("8 ┊ nope ┊ name\n").unwrap_err(),
        ParseFail::Row
    );
    assert_eq!(
        parse_twiggy("8 ┊ 1.00% ┊ name ┊ extra\n").unwrap_err(),
        ParseFail::Row
    );
    assert_eq!(parse_twiggy("8 ┊ 1.00% ┊\n").unwrap_err(), ParseFail::Row);
    assert_eq!(
        parse_twiggy("8 ┊ 1.00% ┊ same\n9 ┊ 1.00% ┊ same\n").unwrap_err(),
        ParseFail::Duplicate
    );
    let mut rows = Vec::new();
    for index in 0..20 {
        rows.push((format!("sym-{index}"), 1));
    }
    rows.push(("sym-0".to_owned(), 1));
    let refs: Vec<(&str, u64)> = rows
        .iter()
        .map(|(name, shallow)| (name.as_str(), *shallow))
        .collect();
    assert!(parse_twiggy(&table(&refs)).is_ok());
}

#[test]
fn retained_header_is_not_a_shallow_table() {
    let text = " Retained Bytes │ Retained % │ Item\n";
    assert_eq!(parse_twiggy(text).unwrap_err(), ParseFail::Retained);
}

#[test]
fn twiggy_skips_the_more_row() {
    let mut text = table(&[("core", 10)]);
    let extra = "     411 ┊    3.41% ┊ ... and 41 more.\n";
    let sigma = text.rfind('Σ').unwrap();
    let line_start = text[..sigma].rfind('\n').unwrap() + 1;
    text.insert_str(line_start, extra);
    let top = parse_twiggy(&text).unwrap();
    assert_eq!(top.rows().len(), 1);
    assert_eq!(top.rows()[0].name, "core");
}

#[test]
fn binding_drift_holds_only_for_empty_text() {
    assert_eq!(binding_gate(""), BindingVerdict::Hold);
    assert_eq!(binding_gate("\n"), BindingVerdict::Drift);
    assert_eq!(binding_gate(" "), BindingVerdict::Drift);
    assert_eq!(
        binding_gate("diff --git a/pkg/yomi.d.ts b/pkg/yomi.d.ts\n"),
        BindingVerdict::Drift
    );
}
