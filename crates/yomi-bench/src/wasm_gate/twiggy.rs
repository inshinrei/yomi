use super::{ParseFail, TOP_ROWS, TwiggyRow, TwiggyTop};

pub fn parse_twiggy(text: &str) -> Result<TwiggyTop, ParseFail> {
    let mut rows = Vec::new();
    for line in text.lines() {
        if let Some(row) = read_line(line)? {
            rows.push(row);
        }
    }
    if rows.len() > TOP_ROWS {
        rows.truncate(TOP_ROWS);
    }
    if has_duplicate(&rows) {
        return Err(ParseFail::Duplicate);
    }
    if rows.is_empty() {
        return Err(ParseFail::Empty);
    }
    Ok(TwiggyTop { rows })
}

fn read_line(line: &str) -> Result<Option<TwiggyRow>, ParseFail> {
    let trimmed = line.trim();
    if trimmed.is_empty() || is_header(trimmed) || is_rule(trimmed) {
        return Ok(None);
    }
    if !trimmed.contains('┊') && trimmed.contains("Retained Bytes") {
        return Err(ParseFail::Retained);
    }
    parse_data_row(trimmed)
}

fn is_header(line: &str) -> bool {
    !line.contains('┊') && line.contains("Shallow") && line.contains("Item")
}

fn is_rule(line: &str) -> bool {
    let mut saw = false;
    for ch in line.chars() {
        if ch == ' ' {
            continue;
        }
        saw = true;
        if !matches!(ch, '─' | '┼' | '│' | '┬' | '┴' | '├' | '┤') {
            return false;
        }
    }
    saw
}

fn parse_data_row(line: &str) -> Result<Option<TwiggyRow>, ParseFail> {
    let mut parts = line.split('┊');
    let bytes = parts.next().ok_or(ParseFail::Row)?;
    let percent = parts.next().ok_or(ParseFail::Row)?;
    let name = parts.next().ok_or(ParseFail::Row)?;
    if parts.next().is_some() {
        return Err(ParseFail::Row);
    }
    if !is_percent(percent.trim()) {
        return Err(ParseFail::Row);
    }
    let shallow = bytes.trim().parse::<u64>().map_err(|_| ParseFail::Row)?;
    let name = name.trim();
    if name.is_empty() {
        return Err(ParseFail::Row);
    }
    if name.starts_with('Σ') || is_more(name) {
        return Ok(None);
    }
    Ok(Some(TwiggyRow {
        name: name.to_owned(),
        shallow,
    }))
}

fn is_more(name: &str) -> bool {
    name.starts_with("... and ") && name.ends_with(" more.")
}

fn is_percent(text: &str) -> bool {
    let Some(number) = text.strip_suffix('%') else {
        return false;
    };
    let mut saw_digit = false;
    let mut saw_dot = false;
    for ch in number.chars() {
        if ch.is_ascii_digit() {
            saw_digit = true;
            continue;
        }
        if ch == '.' && !saw_dot {
            saw_dot = true;
            continue;
        }
        return false;
    }
    saw_digit
}

fn has_duplicate(rows: &[TwiggyRow]) -> bool {
    rows.iter()
        .enumerate()
        .any(|(index, row)| rows[..index].iter().any(|earlier| earlier.name == row.name))
}
