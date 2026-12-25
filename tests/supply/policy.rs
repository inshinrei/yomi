use std::collections::BTreeMap;

enum Value {
    Text(String),
    List(Vec<String>),
}

pub(super) fn denies_multiple_versions(text: &str) -> bool {
    match parse_tables(text)
        .get("bans")
        .and_then(|table| table.get("multiple-versions"))
    {
        Some(Value::Text(value)) => value == "deny",
        _ => false,
    }
}

pub(super) fn policy_hits(text: &str) -> Vec<String> {
    let tables = parse_tables(text);
    let mut hits = Vec::new();
    expect_text(&tables, "bans", "multiple-versions", "deny", &mut hits);
    expect_text(&tables, "advisories", "yanked", "deny", &mut hits);
    expect_text(&tables, "sources", "unknown-git", "deny", &mut hits);
    expect_text(&tables, "sources", "unknown-registry", "deny", &mut hits);
    let licenses = list_at(&tables, "licenses", "allow");
    for name in [
        "MIT",
        "Apache-2.0",
        "BSD-2-Clause",
        "BSD-3-Clause",
        "ISC",
        "Unicode-3.0",
        "Zlib",
    ] {
        if !licenses.iter().any(|item| item == name) {
            hits.push(format!("deny.toml: missing license {name}"));
        }
    }
    let index = "https://github.com/rust-lang/crates.io-index";
    if !list_at(&tables, "sources", "allow-registry")
        .iter()
        .any(|item| item == index)
    {
        hits.push(format!("deny.toml: missing allow-registry {index}"));
    }
    if tables
        .values()
        .any(|table| table.contains_key("vulnerability"))
    {
        hits.push("deny.toml: vulnerability key is rejected by cargo-deny".to_string());
    }
    hits.sort();
    hits
}

fn expect_text(
    tables: &BTreeMap<String, BTreeMap<String, Value>>,
    table: &str,
    key: &str,
    expected: &str,
    hits: &mut Vec<String>,
) {
    match tables.get(table).and_then(|map| map.get(key)) {
        Some(Value::Text(value)) if value == expected => {}
        Some(Value::Text(value)) => hits.push(format!("deny.toml: {table}.{key} is {value}")),
        _ => hits.push(format!("deny.toml: missing {table}.{key}")),
    }
}

fn list_at(
    tables: &BTreeMap<String, BTreeMap<String, Value>>,
    table: &str,
    key: &str,
) -> Vec<String> {
    match tables.get(table).and_then(|map| map.get(key)) {
        Some(Value::List(items)) => items.clone(),
        Some(Value::Text(item)) => vec![item.clone()],
        None => Vec::new(),
    }
}

fn parse_tables(text: &str) -> BTreeMap<String, BTreeMap<String, Value>> {
    let lines: Vec<&str> = text.lines().collect();
    let mut tables: BTreeMap<String, BTreeMap<String, Value>> = BTreeMap::new();
    let mut current = String::new();
    let mut index = 0;
    while index < lines.len() {
        let trimmed = strip_comment(lines[index]).trim().to_string();
        if trimmed.is_empty() {
            index += 1;
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') && !trimmed.contains('=') {
            current = header_name(&trimmed);
            tables.entry(current.clone()).or_default();
            index += 1;
            continue;
        }
        let Some((key, value)) = trimmed.split_once('=') else {
            index += 1;
            continue;
        };
        let key = key.trim();
        if key.is_empty() {
            index += 1;
            continue;
        }
        let mut buf = value.trim().to_string();
        index += 1;
        while !balanced(&buf) && index < lines.len() {
            buf.push(' ');
            buf.push_str(strip_comment(lines[index]).trim());
            index += 1;
        }
        tables
            .entry(current.clone())
            .or_default()
            .insert(key.to_string(), parse_value(&buf));
    }
    tables
}

fn header_name(header: &str) -> String {
    header
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim()
        .replace(['"', '\''], "")
}

fn parse_value(value: &str) -> Value {
    let value = value.trim().trim_end_matches(',').trim();
    if value.starts_with('[') {
        Value::List(array_items(value))
    } else {
        Value::Text(scalar(value).unwrap_or_default())
    }
}

fn array_items(value: &str) -> Vec<String> {
    let bytes = value.as_bytes();
    let mut items = Vec::new();
    let mut depth = 0i32;
    let mut item_start = 0usize;
    for (index, byte) in bytes.iter().enumerate() {
        match byte {
            b'[' => {
                depth += 1;
                if depth == 1 {
                    item_start = index + 1;
                }
            }
            b']' if depth == 1 => {
                push_item(&mut items, &value[item_start..index]);
                depth -= 1;
            }
            b']' => depth -= 1,
            b',' if depth == 1 => {
                push_item(&mut items, &value[item_start..index]);
                item_start = index + 1;
            }
            _ => {}
        }
    }
    items
}

fn push_item(items: &mut Vec<String>, text: &str) {
    if let Some(item) = scalar(text) {
        items.push(item);
    }
}

fn scalar(value: &str) -> Option<String> {
    let value = value.trim().trim_end_matches(',').trim();
    if value.is_empty() {
        return None;
    }
    let bytes = value.as_bytes();
    if bytes[0] == b'"' || bytes[0] == b'\'' {
        let quote = bytes[0];
        let mut out = String::new();
        let mut index = 1;
        while index < bytes.len() && bytes[index] != quote {
            out.push(bytes[index] as char);
            index += 1;
        }
        return (index < bytes.len()).then_some(out);
    }
    let end = value.find([',', '}', ']']).unwrap_or(value.len());
    let token = value[..end].trim();
    if token.is_empty() {
        None
    } else {
        Some(token.to_string())
    }
}

fn balanced(text: &str) -> bool {
    let mut brace = 0i32;
    let mut bracket = 0i32;
    let mut quote = 0u8;
    for byte in text.bytes() {
        if quote != 0 {
            if byte == quote {
                quote = 0;
            }
            continue;
        }
        match byte {
            b'"' | b'\'' => quote = byte,
            b'{' => brace += 1,
            b'}' => brace -= 1,
            b'[' => bracket += 1,
            b']' => bracket -= 1,
            _ => {}
        }
    }
    brace == 0 && bracket == 0
}

fn strip_comment(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut quote = 0u8;
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if quote != 0 {
            if byte == quote {
                quote = 0;
            }
            index += 1;
            continue;
        }
        if byte == b'"' || byte == b'\'' {
            quote = byte;
            index += 1;
            continue;
        }
        if byte == b'#' {
            return line[..index].to_string();
        }
        index += 1;
    }
    line.to_string()
}
