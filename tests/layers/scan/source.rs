mod escape;
pub(crate) use escape::escape_hits;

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
        if j == start {
            i += 1;
            continue;
        }
        let dep = super::norm(&format!("yomi_{}", &blanked[start..j]));
        let line = blanked[..i].bytes().filter(|byte| *byte == b'\n').count() + 1;
        if bytes[k..].starts_with(b"::") {
            found.push((line, dep));
            i = k + 2;
            continue;
        }
        if extern_crate_before(bytes, i) {
            found.push((line, dep));
            i = j;
            continue;
        }
        i += 1;
    }
    found
}

pub(super) fn std_paths(blanked: &str) -> Vec<(usize, &'static str)> {
    let bytes = blanked.as_bytes();
    let mut found = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if let Some((kind, next)) = std_path_at(bytes, i) {
            let line = blanked[..i].bytes().filter(|byte| *byte == b'\n').count() + 1;
            found.push((line, kind));
            i = next.max(i + 1);
            continue;
        }
        i += 1;
    }
    found
}

fn std_path_at(bytes: &[u8], i: usize) -> Option<(&'static str, usize)> {
    if !(at_boundary(bytes, i) && bytes[i..].starts_with(b"std")) {
        return None;
    }
    if bytes.get(i + 3).is_some_and(|byte| ident(*byte)) {
        return None;
    }
    let mut k = skip_ws(bytes, i + 3);
    if !bytes[k..].starts_with(b"::") {
        return None;
    }
    k = skip_ws(bytes, k + 2);
    let (kind, len) = if word_at(bytes, k, b"fs") {
        ("std::fs", 2)
    } else if word_at(bytes, k, b"env") {
        ("std::env", 3)
    } else {
        return None;
    };
    Some((kind, k + len))
}

fn at_boundary(bytes: &[u8], i: usize) -> bool {
    i == 0 || !ident(bytes[i - 1])
}

fn ident(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn skip_ws(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

fn skip_ws_back(bytes: &[u8], mut i: usize) -> usize {
    while i > 0 && bytes[i - 1].is_ascii_whitespace() {
        i -= 1;
    }
    i
}

fn word_at(bytes: &[u8], i: usize, word: &[u8]) -> bool {
    bytes[i..].starts_with(word) && !bytes.get(i + word.len()).is_some_and(|byte| ident(*byte))
}

fn word_ends(bytes: &[u8], end: usize, word: &[u8]) -> bool {
    if end < word.len() {
        return false;
    }
    let start = end - word.len();
    &bytes[start..end] == word
        && at_boundary(bytes, start)
        && !bytes.get(end).is_some_and(|byte| ident(*byte))
}

fn extern_crate_before(bytes: &[u8], name_at: usize) -> bool {
    let mut end = name_at;
    if end >= 2 && bytes[end - 1] == b'#' && bytes[end - 2] == b'r' && at_boundary(bytes, end - 2) {
        end -= 2;
    }
    end = skip_ws_back(bytes, end);
    if !word_ends(bytes, end, b"crate") {
        return false;
    }
    end = skip_ws_back(bytes, end - b"crate".len());
    word_ends(bytes, end, b"extern")
}
