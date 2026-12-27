pub const USER_VERSION_LIMIT: u32 = 2_147_483_647;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Migration {
    pub version: u32,
    pub sql: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MigrationPlan<'a> {
    Current,
    Apply(&'a [Migration]),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlanError {
    TooNew { disk: u32, supported: u32 },
    Invalid,
}

pub fn plan<'a>(
    disk: u32,
    current: u32,
    steps: &'a [Migration],
) -> Result<MigrationPlan<'a>, PlanError> {
    if current > USER_VERSION_LIMIT || !steps_valid(current, steps) {
        return Err(PlanError::Invalid);
    }
    if disk > current {
        return Err(PlanError::TooNew {
            disk,
            supported: current,
        });
    }
    if disk == current {
        return Ok(MigrationPlan::Current);
    }
    let index = usize::try_from(disk).map_err(|_| PlanError::Invalid)?;
    match steps.get(index..) {
        Some(apply) => Ok(MigrationPlan::Apply(apply)),
        None => Err(PlanError::Invalid),
    }
}

fn steps_valid(current: u32, steps: &[Migration]) -> bool {
    if current == 0 {
        return steps.is_empty();
    }
    let Ok(len) = usize::try_from(current) else {
        return false;
    };
    if steps.len() != len {
        return false;
    }
    for (index, step) in steps.iter().enumerate() {
        let Ok(width) = u32::try_from(index) else {
            return false;
        };
        if step.version != width + 1 || step.sql.is_empty() || !sql_allowed(step.sql) {
            return false;
        }
    }
    true
}

fn sql_allowed(sql: &str) -> bool {
    if contains_ascii(sql, b"user_version") {
        return false;
    }
    for piece in sql.split(';') {
        let piece = piece.trim();
        if piece.is_empty() {
            continue;
        }
        let word = first_word(piece);
        if word.is_empty() || forbidden(word) {
            return false;
        }
    }
    true
}

fn first_word(sql: &str) -> &str {
    let bytes = sql.as_bytes();
    let mut end = 0;
    while end < bytes.len() && bytes[end].is_ascii_alphabetic() {
        end += 1;
    }
    &sql[..end]
}

fn forbidden(word: &str) -> bool {
    matches!(
        ascii_lower(word).as_str(),
        "begin" | "commit" | "end" | "rollback" | "savepoint" | "release" | "pragma"
    )
}

fn ascii_lower(word: &str) -> alloc::string::String {
    let mut out = alloc::string::String::with_capacity(word.len());
    for byte in word.bytes() {
        out.push(char::from(byte.to_ascii_lowercase()));
    }
    out
}

fn contains_ascii(haystack: &str, needle: &[u8]) -> bool {
    let bytes = haystack.as_bytes();
    if needle.is_empty() || bytes.len() < needle.len() {
        return false;
    }
    bytes.windows(needle.len()).any(|window| {
        window
            .iter()
            .zip(needle)
            .all(|(have, want)| have.to_ascii_lowercase() == *want)
    })
}
