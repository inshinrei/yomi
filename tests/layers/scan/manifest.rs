use std::collections::BTreeMap;

pub(super) fn dependency_names_with(
    manifest: &str,
    inherited: &BTreeMap<String, String>,
) -> Vec<String> {
    let mut known = workspace_packages(manifest);
    for (alias, package) in inherited {
        known
            .entry(alias.clone())
            .or_insert_with(|| package.clone());
    }
    parse(manifest, &known).deps
}

pub(super) fn workspace_packages(manifest: &str) -> BTreeMap<String, String> {
    parse(manifest, &BTreeMap::new()).workspace
}

struct Parsed {
    deps: Vec<String>,
    workspace: BTreeMap<String, String>,
}

enum Table {
    Deps(BTreeMap<String, String>),
    One(String),
    Ws(BTreeMap<String, String>),
    WsOne {
        alias: String,
        package: Option<String>,
    },
}

fn parse(manifest: &str, inherited: &BTreeMap<String, String>) -> Parsed {
    let lines: Vec<&str> = manifest.lines().collect();
    let mut deps = Vec::new();
    let mut workspace = BTreeMap::new();
    let mut table: Option<Table> = None;
    let mut i = 0;
    while i < lines.len() {
        let trimmed = uncomment(lines[i]).trim().to_string();
        if trimmed.is_empty() {
            i += 1;
            continue;
        }
        if header(&trimmed) {
            flush(&mut table, &mut deps, &mut workspace);
            table = open_header(&trimmed);
            i += 1;
            continue;
        }
        let mut buf = trimmed;
        i += 1;
        while !balanced(&buf) && i < lines.len() {
            buf.push(' ');
            buf.push_str(uncomment(lines[i]).trim());
            i += 1;
        }
        let Some((key, value)) = buf.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        if key.is_empty() {
            continue;
        }
        match &mut table {
            Some(Table::Deps(map) | Table::Ws(map)) => record(map, key, value, inherited),
            Some(Table::One(name)) if key == "package" => {
                if let Some(pkg) = scalar(value) {
                    *name = pkg;
                }
            }
            Some(Table::WsOne { package, .. }) if key == "package" => {
                *package = scalar(value);
            }
            _ => {}
        }
    }
    flush(&mut table, &mut deps, &mut workspace);
    Parsed { deps, workspace }
}

fn flush(
    table: &mut Option<Table>,
    deps: &mut Vec<String>,
    workspace: &mut BTreeMap<String, String>,
) {
    match table.take() {
        Some(Table::Deps(map)) => deps.extend(map.into_values()),
        Some(Table::One(name)) => deps.push(name),
        Some(Table::Ws(map)) => workspace.extend(map),
        Some(Table::WsOne { alias, package }) => {
            workspace.insert(alias.clone(), package.unwrap_or(alias));
        }
        None => {}
    }
}

fn open_header(header: &str) -> Option<Table> {
    let inner = header
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim();
    let segs = segments(inner);
    let ws = segs.first().is_some_and(|seg| seg == "workspace");
    let at = segs.iter().position(|seg| {
        matches!(
            seg.as_str(),
            "dependencies" | "dev-dependencies" | "build-dependencies"
        )
    })?;
    match (ws, segs.get(at + 1).cloned()) {
        (false, None) => Some(Table::Deps(BTreeMap::new())),
        (false, Some(dep)) => Some(Table::One(dep)),
        (true, None) => Some(Table::Ws(BTreeMap::new())),
        (true, Some(alias)) => Some(Table::WsOne {
            alias,
            package: None,
        }),
    }
}

fn record(
    map: &mut BTreeMap<String, String>,
    key: &str,
    value: &str,
    inherited: &BTreeMap<String, String>,
) {
    let mut parts = key.split('.');
    let base = unquote(parts.next().unwrap_or(key).trim());
    if base.is_empty() {
        return;
    }
    match parts.next().map(str::trim) {
        Some("package") => {
            if let Some(pkg) = scalar(value) {
                map.insert(base, pkg);
            }
        }
        Some("workspace") => {
            let pkg = if scalar(value).as_deref() == Some("true") {
                inherited
                    .get(&base)
                    .cloned()
                    .unwrap_or_else(|| base.clone())
            } else {
                base.clone()
            };
            map.insert(base, pkg);
        }
        Some(_) => {
            map.entry(base.clone()).or_insert_with(|| base.clone());
        }
        None => {
            map.insert(base.clone(), resolve_inline(&base, value, inherited));
        }
    }
}

fn resolve_inline(base: &str, value: &str, inherited: &BTreeMap<String, String>) -> String {
    if let Some(pkg) = field(value, b"package") {
        return pkg;
    }
    if field(value, b"workspace").as_deref() == Some("true") {
        return inherited
            .get(base)
            .cloned()
            .unwrap_or_else(|| base.to_string());
    }
    base.to_string()
}

fn segments(inner: &str) -> Vec<String> {
    let mut segs = Vec::new();
    let mut cur = String::new();
    let mut quote = None;
    for ch in inner.chars() {
        if let Some(q) = quote {
            cur.push(ch);
            if ch == q {
                quote = None;
            }
            continue;
        }
        if ch == '"' || ch == '\'' {
            quote = Some(ch);
            cur.push(ch);
            continue;
        }
        if ch == '.' {
            if !cur.trim().is_empty() {
                segs.push(unquote(cur.trim()));
            }
            cur.clear();
            continue;
        }
        cur.push(ch);
    }
    if !cur.trim().is_empty() {
        segs.push(unquote(cur.trim()));
    }
    segs
}

fn header(line: &str) -> bool {
    let bytes = line.as_bytes();
    if bytes.first() != Some(&b'[') {
        return false;
    }
    let mut quote = 0u8;
    let mut closed = false;
    for (index, byte) in bytes.iter().enumerate() {
        if quote != 0 {
            if *byte == quote {
                quote = 0;
            }
            continue;
        }
        if *byte == b'"' || *byte == b'\'' {
            quote = *byte;
            continue;
        }
        if *byte == b']' {
            closed = bytes[index + 1..]
                .iter()
                .all(|item| item.is_ascii_whitespace());
        }
    }
    closed
}

fn uncomment(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut quote = 0u8;
    let mut i = 0;
    while i < bytes.len() {
        let byte = bytes[i];
        if quote != 0 {
            if byte == b'\\' {
                i += 2;
                continue;
            }
            if byte == quote {
                quote = 0;
            }
            i += 1;
            continue;
        }
        if byte == b'"' || byte == b'\'' {
            quote = byte;
            i += 1;
            continue;
        }
        if byte == b'#' {
            return line[..i].to_string();
        }
        i += 1;
    }
    line.to_string()
}

fn balanced(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut curly = 0i32;
    let mut square = 0i32;
    let mut i = 0;
    while i < bytes.len() {
        let byte = bytes[i];
        if byte == b'"' || byte == b'\'' {
            let quote = byte;
            i += 1;
            while i < bytes.len() && bytes[i] != quote {
                i += if bytes[i] == b'\\' { 2 } else { 1 };
            }
            i += 1;
            continue;
        }
        match byte {
            b'{' => curly += 1,
            b'}' => curly -= 1,
            b'[' => square += 1,
            b']' => square -= 1,
            _ => {}
        }
        i += 1;
    }
    curly == 0 && square == 0
}

fn field(value: &str, key: &[u8]) -> Option<String> {
    let bytes = value.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let matched = bytes[i..].starts_with(key)
            && (i == 0 || !ident(bytes[i - 1]))
            && (i + key.len() >= bytes.len() || !ident(bytes[i + key.len()]));
        if matched {
            let mut j = i + key.len();
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if bytes.get(j) == Some(&b'=') {
                j += 1;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if let Some(text) = quoted(value, j) {
                    return Some(text);
                }
                if let Some(text) = bare_token(value, j) {
                    return Some(text);
                }
            }
        }
        i += 1;
    }
    None
}

fn scalar(value: &str) -> Option<String> {
    let value = value.trim();
    if value.starts_with('{') || value.starts_with('[') {
        return None;
    }
    if let Some(text) = quoted(value, 0) {
        return Some(text);
    }
    let token = value.split_whitespace().next()?;
    token.bytes().all(byte_name).then(|| token.to_string())
}

fn bare_token(value: &str, start: usize) -> Option<String> {
    let bytes = value.as_bytes();
    let mut end = start;
    while end < bytes.len() && byte_name(bytes[end]) {
        end += 1;
    }
    (end > start).then(|| value[start..end].to_string())
}

fn quoted(value: &str, start: usize) -> Option<String> {
    let bytes = value.as_bytes();
    let quote = *bytes.get(start)?;
    if quote != b'"' && quote != b'\'' {
        return None;
    }
    let mut out = String::new();
    let mut i = start + 1;
    while i < bytes.len() && bytes[i] != quote {
        out.push(bytes[i] as char);
        i += 1;
    }
    (i < bytes.len()).then_some(out)
}

fn unquote(text: &str) -> String {
    let bytes = text.as_bytes();
    if bytes.len() >= 2 {
        let (open, close) = (bytes[0], bytes[bytes.len() - 1]);
        if (open == b'"' || open == b'\'') && open == close {
            return text[1..text.len() - 1].to_string();
        }
    }
    text.to_string()
}

fn ident(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn byte_name(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte.is_ascii_digit() || byte == b'_' || byte == b'-'
}
