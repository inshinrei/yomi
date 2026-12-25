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
    let aliases = std_aliases(bytes);
    let mut found = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if let Some(next) = std_item(bytes, i, &aliases, blanked, &mut found) {
            i = next.max(i + 1);
            continue;
        }
        i += 1;
    }
    found
}

fn std_item(
    bytes: &[u8],
    i: usize,
    aliases: &[Vec<u8>],
    blanked: &str,
    found: &mut Vec<(usize, &'static str)>,
) -> Option<usize> {
    if let Some(next) = std_prefix(bytes, i, blanked, found) {
        return Some(next);
    }
    let width = aliases
        .iter()
        .find_map(|name| alias_width(bytes, i, name))?;
    let mut k = skip_ws(bytes, i + width);
    if !bytes[k..].starts_with(b"::") {
        return None;
    }
    k = skip_ws(bytes, k + 2);
    if bytes.get(k) == Some(&b'{') {
        return Some(scan_std_group(bytes, k, blanked, found));
    }
    let (kind, next) = banned_std(bytes, k)?;
    found.push((line_at(blanked, i), kind));
    Some(next)
}

fn std_prefix(
    bytes: &[u8],
    i: usize,
    blanked: &str,
    found: &mut Vec<(usize, &'static str)>,
) -> Option<usize> {
    if !(at_boundary(bytes, i) && word_at(bytes, i, b"std")) {
        return None;
    }
    let mut k = skip_ws(bytes, i + 3);
    if !bytes[k..].starts_with(b"::") {
        return None;
    }
    k = skip_ws(bytes, k + 2);
    if bytes.get(k) == Some(&b'{') {
        return Some(scan_std_group(bytes, k, blanked, found));
    }
    let (kind, next) = banned_std(bytes, k)?;
    found.push((line_at(blanked, i), kind));
    Some(next)
}

fn scan_std_group(
    bytes: &[u8],
    open: usize,
    blanked: &str,
    found: &mut Vec<(usize, &'static str)>,
) -> usize {
    let mut depth = 1i32;
    let mut i = open + 1;
    while i < bytes.len() && depth > 0 {
        match bytes[i] {
            b'{' => {
                depth += 1;
                i += 1;
            }
            b'}' => {
                depth -= 1;
                i += 1;
            }
            _ => {
                if let Some((kind, next)) = banned_std(bytes, i) {
                    found.push((line_at(blanked, i), kind));
                    i = next;
                    continue;
                }
                i += 1;
            }
        }
    }
    i
}

fn banned_std(bytes: &[u8], i: usize) -> Option<(&'static str, usize)> {
    if !at_boundary(bytes, i) {
        return None;
    }
    let start = if bytes[i..].starts_with(b"r#") {
        i + 2
    } else {
        i
    };
    if word_at(bytes, start, b"fs") {
        Some(("std::fs", start + 2))
    } else if word_at(bytes, start, b"env") {
        Some(("std::env", start + 3))
    } else {
        None
    }
}

fn alias_width(bytes: &[u8], i: usize, name: &[u8]) -> Option<usize> {
    if !at_boundary(bytes, i) {
        return None;
    }
    let (start, prefix) = if bytes[i..].starts_with(b"r#") {
        (i + 2, 2)
    } else {
        (i, 0)
    };
    word_at(bytes, start, name).then_some(prefix + name.len())
}

fn std_aliases(bytes: &[u8]) -> Vec<Vec<u8>> {
    let mut aliases = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if at_boundary(bytes, i) && word_at(bytes, i, b"use") {
            let std_at = skip_ws(bytes, i + 3);
            if word_at(bytes, std_at, b"std") {
                note_alias(bytes, skip_ws(bytes, std_at + 3), &mut aliases);
            }
        } else if at_boundary(bytes, i) && word_at(bytes, i, b"extern") {
            let crate_at = skip_ws(bytes, i + 6);
            if word_at(bytes, crate_at, b"crate") {
                let std_at = skip_ws(bytes, crate_at + 5);
                if word_at(bytes, std_at, b"std") {
                    note_alias(bytes, skip_ws(bytes, std_at + 3), &mut aliases);
                }
            }
        }
        i += 1;
    }
    aliases
}

fn note_alias(bytes: &[u8], i: usize, aliases: &mut Vec<Vec<u8>>) {
    if !word_at(bytes, i, b"as") {
        return;
    }
    let mut name = skip_ws(bytes, i + 2);
    if at_boundary(bytes, name) && bytes[name..].starts_with(b"r#") {
        name += 2;
    }
    let mut end = name;
    while end < bytes.len() && ident(bytes[end]) {
        end += 1;
    }
    if end > name {
        aliases.push(bytes[name..end].to_vec());
    }
}

fn line_at(text: &str, index: usize) -> usize {
    text[..index.min(text.len())]
        .bytes()
        .filter(|byte| *byte == b'\n')
        .count()
        + 1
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
