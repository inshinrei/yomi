//! Quote-aware Cargo.toml scan used by the race-harness gate.

pub(super) fn field_rest<'a>(value: &'a str, field: &str) -> Option<&'a str> {
    let bytes = value.as_bytes();
    let needle = field.as_bytes();
    if needle.is_empty() {
        return None;
    }
    let mut index = 0;
    let mut quote = 0u8;
    while index < bytes.len() {
        let byte = bytes[index];
        if quote != 0 {
            if byte == b'\\' && quote == b'"' && index + 1 < bytes.len() {
                index += 2;
                continue;
            }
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
        if bytes[index..].starts_with(needle) {
            let before = index == 0 || !name_byte(bytes[index - 1]);
            let after = index + needle.len();
            if before && after < bytes.len() && matches!(bytes[after], b'=' | b' ' | b'\t') {
                let rest = value[after..].trim_start();
                if let Some(rest) = rest.strip_prefix('=') {
                    return Some(rest.trim_start());
                }
            }
        }
        index += 1;
    }
    None
}

fn name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'
}

pub(super) fn array_tokens(value: &str) -> Vec<String> {
    let bytes = value.as_bytes();
    let mut start = 0;
    while start < bytes.len() && bytes[start] != b'[' {
        start += 1;
    }
    if start == bytes.len() {
        return Vec::new();
    }
    let mut depth = 0i32;
    let mut quote = 0u8;
    let mut end = start;
    while end < bytes.len() {
        let byte = bytes[end];
        if quote != 0 {
            if byte == quote {
                quote = 0;
            }
            end += 1;
            continue;
        }
        match byte {
            b'"' | b'\'' => quote = byte,
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    return quoted_strings(&value[start + 1..end]);
                }
            }
            _ => {}
        }
        end += 1;
    }
    Vec::new()
}

pub(super) fn quoted_strings(value: &str) -> Vec<String> {
    let bytes = value.as_bytes();
    let mut out = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if (bytes[index] == b'"' || bytes[index] == b'\'')
            && let Some((text, next)) = take_quote(value, index)
        {
            out.push(text);
            index = next;
            continue;
        }
        index += 1;
    }
    out
}

pub(super) fn scalar(value: &str) -> Option<String> {
    let value = value.trim().trim_end_matches(',').trim();
    let bytes = value.as_bytes();
    let first = *bytes.first()?;
    if first == b'"' || first == b'\'' {
        return take_quote(value, 0).map(|(text, _)| text);
    }
    let end = value.find([',', '}', ']']).unwrap_or(value.len());
    let token = value[..end].trim();
    if token.is_empty() {
        None
    } else {
        Some(token.to_string())
    }
}

fn take_quote(value: &str, start: usize) -> Option<(String, usize)> {
    let bytes = value.as_bytes();
    let quote = *bytes.get(start)?;
    if quote != b'"' && quote != b'\'' {
        return None;
    }
    let mut out = String::new();
    let mut index = start + 1;
    while index < bytes.len() {
        if bytes[index] == b'\\' && quote == b'"' {
            index += 1;
            out.push((*bytes.get(index)?) as char);
            index += 1;
            continue;
        }
        if bytes[index] == quote {
            return Some((out, index + 1));
        }
        out.push(bytes[index] as char);
        index += 1;
    }
    None
}

pub(super) fn unquote(text: &str) -> String {
    scalar(text).unwrap_or_default()
}

pub(super) fn split_eq(line: &str) -> Option<(&str, &str)> {
    let bytes = line.as_bytes();
    let mut quote = 0u8;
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
        if *byte == b'=' {
            let key = line[..index].trim();
            if key.is_empty() {
                return None;
            }
            return Some((key, line[index + 1..].trim()));
        }
    }
    None
}

pub(super) fn is_header(line: &str) -> bool {
    if !line.starts_with('[') || !line.ends_with(']') {
        return false;
    }
    let mut quote = 0u8;
    for byte in line.bytes() {
        if quote != 0 {
            if byte == quote {
                quote = 0;
            }
            continue;
        }
        if byte == b'"' || byte == b'\'' {
            quote = byte;
            continue;
        }
        if byte == b'=' {
            return false;
        }
    }
    quote == 0
}

pub(super) fn segments(inner: &str) -> Vec<String> {
    let mut segs = Vec::new();
    let mut cur = String::new();
    let mut quote = 0u8;
    for byte in inner.bytes() {
        if quote != 0 {
            if byte == quote {
                quote = 0;
            } else {
                cur.push(byte as char);
            }
            continue;
        }
        if byte == b'"' || byte == b'\'' {
            quote = byte;
            continue;
        }
        if byte == b'.' {
            let part = cur.trim().to_string();
            if !part.is_empty() {
                segs.push(part);
            }
            cur.clear();
            continue;
        }
        cur.push(byte as char);
    }
    let part = cur.trim().to_string();
    if !part.is_empty() {
        segs.push(part);
    }
    segs
}

pub(super) fn balanced(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut brace = 0i32;
    let mut bracket = 0i32;
    let mut quote = 0u8;
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if quote != 0 {
            if byte == b'\\' && quote == b'"' && index + 1 < bytes.len() {
                index += 2;
                continue;
            }
            if byte == quote {
                quote = 0;
            }
            index += 1;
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
        index += 1;
    }
    brace == 0 && bracket == 0 && quote == 0
}

pub(super) fn strip_comment(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut quote = 0u8;
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if quote != 0 {
            if byte == b'\\' && quote == b'"' && index + 1 < bytes.len() {
                index += 2;
                continue;
            }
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
