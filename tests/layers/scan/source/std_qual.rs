use super::std_path::{note_std_binding, std_introduced};
use super::{at_boundary, ident, skip_ws, word_at};

pub(crate) fn module_prefix(place: &str) -> Vec<Vec<u8>> {
    let Some((_, rel)) = place.rsplit_once("/src/") else {
        return Vec::new();
    };
    let mut parts: Vec<&str> = rel.split('/').filter(|part| !part.is_empty()).collect();
    let Some(last) = parts.pop() else {
        return Vec::new();
    };
    if last != "lib.rs"
        && last != "main.rs"
        && last != "mod.rs"
        && let Some(stem) = last.strip_suffix(".rs")
    {
        parts.push(stem);
    }
    parts
        .into_iter()
        .map(|part| part.as_bytes().to_vec())
        .collect()
}

pub(crate) fn export_paths(blanked: &str, prefix: &[Vec<u8>]) -> Vec<Vec<Vec<u8>>> {
    let bytes = blanked.as_bytes();
    let mut stack = prefix.to_vec();
    let base = stack.len();
    let mut ends = Vec::new();
    let mut exports = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        while ends.last().is_some_and(|end| i >= *end) {
            ends.pop();
            stack.pop();
        }
        if let Some(end) = hidden_body(bytes, i) {
            i = end;
            continue;
        }
        if let Some((name, end)) = mod_body(bytes, i) {
            stack.push(name);
            ends.push(end);
        }
        for name in aliases_at(bytes, i) {
            let mut path = stack.clone();
            path.push(name);
            if !exports.contains(&path) {
                exports.push(path);
            }
        }
        i += 1;
        if stack.len() < base {
            stack.resize(base, Vec::new());
        }
    }
    exports
}

pub(crate) fn export_alias(bytes: &[u8], i: usize, exports: &[Vec<Vec<u8>>]) -> Option<usize> {
    if exports.is_empty() || !at_boundary(bytes, i) {
        return None;
    }
    let mut k = i;
    if bytes[k..].starts_with(b"::") {
        k = skip_ws(bytes, k + 2);
    } else if word_at(bytes, k, b"crate") {
        k = skip_ws(bytes, k + 5);
        if !bytes.get(k..).is_some_and(|rest| rest.starts_with(b"::")) {
            return None;
        }
        k = skip_ws(bytes, k + 2);
    } else {
        return None;
    }
    let mut segs = Vec::new();
    loop {
        let (start, end) = ident_span(bytes, k)?;
        segs.push((start, end));
        k = skip_ws(bytes, end);
        if exports.iter().any(|path| path_eq(bytes, &segs, path))
            && bytes.get(k..).is_some_and(|rest| rest.starts_with(b"::"))
        {
            return Some(end);
        }
        if !bytes.get(k..).is_some_and(|rest| rest.starts_with(b"::")) {
            return None;
        }
        k = skip_ws(bytes, k + 2);
    }
}

fn aliases_at(bytes: &[u8], i: usize) -> Vec<Vec<u8>> {
    let mut names = Vec::new();
    if at_boundary(bytes, i) && word_at(bytes, i, b"use") {
        if let Some(after) = std_introduced(bytes, skip_ws(bytes, i + 3)) {
            note_std_binding(bytes, after, &mut names);
        }
    } else if at_boundary(bytes, i) && word_at(bytes, i, b"extern") {
        let crate_at = skip_ws(bytes, i + 6);
        if word_at(bytes, crate_at, b"crate")
            && let Some(after) = std_introduced(bytes, skip_ws(bytes, crate_at + 5))
        {
            note_std_binding(bytes, after, &mut names);
        }
    }
    names.retain(|name| name != b"std");
    names
}

fn hidden_body(bytes: &[u8], i: usize) -> Option<usize> {
    if !at_boundary(bytes, i) {
        return None;
    }
    let hide = [b"fn".as_slice(), b"impl".as_slice(), b"trait".as_slice()]
        .iter()
        .any(|word| word_at(bytes, i, word));
    if !hide {
        return None;
    }
    let mut k = i;
    while k < bytes.len() && bytes[k] != b'{' && bytes[k] != b';' {
        k += 1;
    }
    (bytes.get(k) == Some(&b'{')).then(|| brace_end(bytes, k))
}

fn mod_body(bytes: &[u8], i: usize) -> Option<(Vec<u8>, usize)> {
    if !(at_boundary(bytes, i) && word_at(bytes, i, b"mod")) {
        return None;
    }
    let (start, end) = ident_span(bytes, skip_ws(bytes, i + 3))?;
    let k = skip_ws(bytes, end);
    if bytes.get(k) != Some(&b'{') {
        return None;
    }
    Some((bytes[start..end].to_vec(), brace_end(bytes, k)))
}

fn brace_end(bytes: &[u8], open: usize) -> usize {
    let mut depth = 0i32;
    let mut j = open;
    while j < bytes.len() {
        if bytes[j] == b'{' {
            depth += 1;
        } else if bytes[j] == b'}' {
            depth -= 1;
            if depth == 0 {
                return j + 1;
            }
        }
        j += 1;
    }
    bytes.len()
}

fn ident_span(bytes: &[u8], i: usize) -> Option<(usize, usize)> {
    if !at_boundary(bytes, i) {
        return None;
    }
    let mut k = i;
    if bytes[k..].starts_with(b"r#") {
        k += 2;
    }
    let start = k;
    while k < bytes.len() && ident(bytes[k]) {
        k += 1;
    }
    (k > start).then_some((start, k))
}

fn path_eq(bytes: &[u8], segs: &[(usize, usize)], path: &[Vec<u8>]) -> bool {
    segs.len() == path.len()
        && segs
            .iter()
            .zip(path)
            .all(|((start, end), part)| &bytes[*start..*end] == part.as_slice())
}
