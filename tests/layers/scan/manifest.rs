use std::collections::BTreeMap;

pub(super) fn dependency_names(manifest: &str) -> Vec<String> {
    let lines: Vec<&str> = manifest.lines().collect();
    let mut deps = Vec::new();
    let mut keys: Option<BTreeMap<String, String>> = None;
    let mut one: Option<String> = None;
    let mut i = 0;
    while i < lines.len() {
        let trimmed = uncomment(lines[i]).trim().to_string();
        if trimmed.is_empty() {
            i += 1;
            continue;
        }
        if header(&trimmed) {
            flush(&mut keys, &mut one, &mut deps);
            (keys, one) = open_header(&trimmed);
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
        if let Some(map) = &mut keys {
            record(map, key, value);
        } else if key == "package"
            && let Some(pkg) = scalar(value)
        {
            one = Some(pkg);
        }
    }
    flush(&mut keys, &mut one, &mut deps);
    deps
}

fn flush(
    keys: &mut Option<BTreeMap<String, String>>,
    one: &mut Option<String>,
    deps: &mut Vec<String>,
) {
    if let Some(map) = keys.take() {
        deps.extend(map.into_values());
    }
    if let Some(name) = one.take() {
        deps.push(name);
    }
}

fn open_header(header: &str) -> (Option<BTreeMap<String, String>>, Option<String>) {
    let inner = header
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim();
    let segs = segments(inner);
    if segs.first().is_some_and(|seg| seg == "workspace") {
        return (None, None);
    }
    let Some(at) = segs.iter().position(|seg| {
        matches!(
            seg.as_str(),
            "dependencies" | "dev-dependencies" | "build-dependencies"
        )
    }) else {
        return (None, None);
    };
    if at + 1 == segs.len() {
        (Some(BTreeMap::new()), None)
    } else {
        (None, Some(segs[at + 1].clone()))
    }
}

fn record(map: &mut BTreeMap<String, String>, key: &str, value: &str) {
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
        Some(_) => {
            map.entry(base.clone()).or_insert(base);
        }
        None => {
            map.insert(base.clone(), field(value, b"package").unwrap_or(base));
        }
    }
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
