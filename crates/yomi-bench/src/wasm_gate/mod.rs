#![forbid(unsafe_code)]

mod twiggy;

#[cfg(test)]
mod tests;

pub use twiggy::parse_twiggy;

pub const CORE_GZIP_CAP: u64 = 140 * 1024;
pub const TOTAL_GZIP_CAP: u64 = 450 * 1024;
pub const SOAK_EVENTS: u64 = 10_000;
pub const SOAK_SCROLLS: u64 = 50_000;
pub const TOP_ROWS: usize = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Budget {
    Core,
    Total,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SizeVerdict {
    Hold,
    Over(Budget),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Soak {
    pub events: u64,
    pub scrolls: u64,
    pub watermark: u64,
    pub after: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoakProtocol {
    Events,
    Scrolls,
    Watermark,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoakVerdict {
    Hold,
    Memory,
    Protocol(SoakProtocol),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TwiggyRow {
    pub name: String,
    pub shallow: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TwiggyTop {
    rows: Vec<TwiggyRow>,
}

impl TwiggyTop {
    pub fn rows(&self) -> &[TwiggyRow] {
        &self.rows
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParseFail {
    Row,
    Duplicate,
    Retained,
    Empty,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TwiggyVerdict {
    Hold,
    Absent(String),
    Over(String),
    Empty,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BindingVerdict {
    Hold,
    Drift,
}

pub fn size_gate(budget: Budget, gzip_len: u64) -> SizeVerdict {
    let cap = match budget {
        Budget::Core => CORE_GZIP_CAP,
        Budget::Total => TOTAL_GZIP_CAP,
    };
    if gzip_len > cap {
        SizeVerdict::Over(budget)
    } else {
        SizeVerdict::Hold
    }
}

pub fn soak_gate(sample: Soak) -> SoakVerdict {
    if sample.events != SOAK_EVENTS {
        return SoakVerdict::Protocol(SoakProtocol::Events);
    }
    if sample.scrolls != SOAK_SCROLLS {
        return SoakVerdict::Protocol(SoakProtocol::Scrolls);
    }
    if sample.watermark == 0 {
        return SoakVerdict::Protocol(SoakProtocol::Watermark);
    }
    if over_ratio(sample.watermark, sample.after) {
        return SoakVerdict::Memory;
    }
    SoakVerdict::Hold
}

pub fn twiggy_gate(baseline: &TwiggyTop, candidate: &TwiggyTop) -> TwiggyVerdict {
    if candidate.rows.is_empty() {
        return TwiggyVerdict::Empty;
    }
    for row in &candidate.rows {
        let Some(base) = baseline.rows.iter().find(|item| item.name == row.name) else {
            return TwiggyVerdict::Absent(row.name.clone());
        };
        if over_ratio(base.shallow, row.shallow) {
            return TwiggyVerdict::Over(row.name.clone());
        }
    }
    TwiggyVerdict::Hold
}

pub fn binding_gate(diff: &str) -> BindingVerdict {
    if diff.is_empty() {
        BindingVerdict::Hold
    } else {
        BindingVerdict::Drift
    }
}

fn over_ratio(baseline: u64, candidate: u64) -> bool {
    u128::from(candidate) * 100 > u128::from(baseline) * 115
}
