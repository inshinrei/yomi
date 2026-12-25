pub(super) fn blank_non_code(source: &str) -> String {
    let bytes = source.as_bytes();
    let mut out = vec![b' '; bytes.len()];
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\n' {
            out[i] = b'\n';
            i += 1;
            continue;
        }
        if let Some(end) = noise_end(bytes, i)
            && end > i
        {
            i = end;
            continue;
        }
        out[i] = bytes[i];
        i += 1;
    }
    String::from_utf8(out)
        .unwrap_or_else(|err| String::from_utf8_lossy(err.as_bytes()).into_owned())
}

fn noise_end(bytes: &[u8], i: usize) -> Option<usize> {
    if at_boundary(bytes, i) {
        for prefix in [b"br".as_slice(), b"cr".as_slice(), b"r".as_slice()] {
            if let Some(end) = raw_end(bytes, i, prefix) {
                return Some(end);
            }
        }
        if bytes[i..].starts_with(b"b\"") || bytes[i..].starts_with(b"c\"") {
            return cooked_end(bytes, i + 1);
        }
        if bytes[i..].starts_with(b"b'") {
            return char_end(bytes, i + 1);
        }
    }
    match bytes.get(i) {
        Some(b'"') => cooked_end(bytes, i),
        Some(b'\'') => char_end(bytes, i),
        Some(b'/') => comment_end(bytes, i),
        _ => None,
    }
}

fn raw_end(bytes: &[u8], i: usize, prefix: &[u8]) -> Option<usize> {
    if !bytes[i..].starts_with(prefix) {
        return None;
    }
    let mut j = i + prefix.len();
    let mut hashes = 0usize;
    while bytes.get(j) == Some(&b'#') {
        hashes += 1;
        j += 1;
    }
    if bytes.get(j) != Some(&b'"') {
        return None;
    }
    j += 1;
    while j < bytes.len() {
        if bytes[j] == b'"' && (0..hashes).all(|n| bytes.get(j + 1 + n) == Some(&b'#')) {
            return Some(j + 1 + hashes);
        }
        j += 1;
    }
    Some(bytes.len())
}

fn cooked_end(bytes: &[u8], i: usize) -> Option<usize> {
    if bytes.get(i) != Some(&b'"') {
        return None;
    }
    let mut j = i + 1;
    while j < bytes.len() {
        if bytes[j] == b'\\' {
            j += 2;
            continue;
        }
        if bytes[j] == b'"' {
            return Some(j + 1);
        }
        j += 1;
    }
    Some(bytes.len())
}

fn char_end(bytes: &[u8], i: usize) -> Option<usize> {
    if bytes.get(i) != Some(&b'\'') {
        return None;
    }
    let mut j = i + 1;
    if bytes.get(j) == Some(&b'\\') {
        j += 1;
        if bytes.get(j) == Some(&b'x') {
            j += 3;
        } else if bytes.get(j) == Some(&b'u') && bytes.get(j + 1) == Some(&b'{') {
            j += 2;
            while j < bytes.len() && bytes[j] != b'}' {
                j += 1;
            }
            j += 1;
        } else {
            j += 1;
        }
        return (bytes.get(j) == Some(&b'\'')).then_some(j + 1);
    }
    let len = match bytes.get(j)? {
        0x00..=0x7F => 1,
        b if b & 0xE0 == 0xC0 => 2,
        b if b & 0xF0 == 0xE0 => 3,
        b if b & 0xF8 == 0xF0 => 4,
        _ => 1,
    };
    (bytes
        .get(j)
        .is_some_and(|byte| *byte != b'\'' && *byte != b'\n')
        && bytes.get(j + len) == Some(&b'\''))
    .then_some(j + len + 1)
}

fn comment_end(bytes: &[u8], i: usize) -> Option<usize> {
    if bytes.get(i + 1) == Some(&b'/') {
        return Some(
            bytes
                .iter()
                .skip(i + 2)
                .position(|byte| *byte == b'\n')
                .map_or(bytes.len(), |n| i + 2 + n),
        );
    }
    if bytes.get(i + 1) != Some(&b'*') {
        return None;
    }
    let mut j = i + 2;
    let mut depth = 1i32;
    while j + 1 < bytes.len() {
        if bytes[j] == b'/' && bytes[j + 1] == b'*' {
            depth += 1;
            j += 2;
            continue;
        }
        if bytes[j] == b'*' && bytes[j + 1] == b'/' {
            depth -= 1;
            j += 2;
            if depth == 0 {
                return Some(j);
            }
            continue;
        }
        j += 1;
    }
    Some(bytes.len())
}

pub(super) fn yomi_paths(blanked: &str) -> Vec<(usize, String)> {
    let bytes = blanked.as_bytes();
    let mut found = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if !(at_boundary(bytes, i) && bytes[i..].starts_with(b"yomi_")) {
            i += 1;
            continue;
        }
        let mut j = i + 5;
        let start = j;
        while j < bytes.len() && ident(bytes[j]) {
            j += 1;
        }
        let mut k = j;
        while k < bytes.len() && bytes[k].is_ascii_whitespace() {
            k += 1;
        }
        if j == start || !bytes[k..].starts_with(b"::") {
            i += 1;
            continue;
        }
        let line = blanked[..i].bytes().filter(|byte| *byte == b'\n').count() + 1;
        found.push((line, super::norm(&format!("yomi_{}", &blanked[start..j]))));
        i = k + 2;
    }
    found
}

fn at_boundary(bytes: &[u8], i: usize) -> bool {
    i == 0 || !ident(bytes[i - 1])
}

fn ident(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}
