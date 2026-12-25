use super::{at_boundary, ident, skip_ws, word_at};

pub(crate) fn std_paths(blanked: &str, place: &str) -> Vec<(usize, &'static str)> {
    let (aliases, invoked) = std_state(blanked, &[]);
    let exports = super::std_qual::export_paths(blanked, &super::std_qual::module_prefix(place));
    std_paths_using(blanked, &aliases, &exports, invoked)
}

pub(crate) fn std_state(blanked: &str, prior: &[Vec<u8>]) -> (Vec<Vec<u8>>, bool) {
    let bytes = blanked.as_bytes();
    let pastes = super::std_paste::paste_macros(blanked);
    (
        std_aliases(bytes, prior),
        super::std_paste::std_invoked(blanked, &pastes),
    )
}

pub(crate) fn local_aliases(blanked: &str, known: &[Vec<u8>]) -> Vec<Vec<u8>> {
    let bytes = blanked.as_bytes();
    let mut aliases = Vec::new();
    collect_introductions(bytes, &mut aliases);
    note_renames(bytes, known, &mut aliases);
    aliases
}

pub(crate) fn std_paths_using(
    blanked: &str,
    aliases: &[Vec<u8>],
    exports: &[Vec<Vec<u8>>],
    invoked: bool,
) -> Vec<(usize, &'static str)> {
    let bytes = blanked.as_bytes();
    let mut found = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if let Some(next) = std_item(bytes, i, aliases, exports, blanked, invoked, &mut found) {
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
    exports: &[Vec<Vec<u8>>],
    blanked: &str,
    invoked: bool,
    found: &mut Vec<(usize, &'static str)>,
) -> Option<usize> {
    if let Some(next) = pasted_dollar(bytes, i, blanked, invoked, found) {
        return Some(next);
    }
    if let Some(next) = std_prefix(bytes, i, blanked, found) {
        return Some(next);
    }
    if let Some(width) = aliases.iter().find_map(|name| alias_width(bytes, i, name)) {
        let mut k = skip_ws(bytes, i + width);
        if bytes.get(k..).is_some_and(|rest| rest.starts_with(b"::")) {
            k = skip_ws(bytes, k + 2);
            return path_tail(bytes, k, blanked, i, found);
        }
    }
    let at = super::std_qual::export_alias(bytes, i, exports)?;
    let mut k = skip_ws(bytes, at);
    if !bytes.get(k..).is_some_and(|rest| rest.starts_with(b"::")) {
        return None;
    }
    k = skip_ws(bytes, k + 2);
    path_tail(bytes, k, blanked, i, found)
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
    path_tail(bytes, k, blanked, i, found)
}

fn path_tail(
    bytes: &[u8],
    k: usize,
    blanked: &str,
    at: usize,
    found: &mut Vec<(usize, &'static str)>,
) -> Option<usize> {
    if bytes.get(k) == Some(&b'{') {
        return Some(scan_std_group(bytes, k, blanked, found));
    }
    if bytes.get(k) == Some(&b'*') {
        found.push((line_at(blanked, at), "std::*"));
        return Some(k + 1);
    }
    if bytes.get(k) == Some(&b'$') {
        let mut j = k + 1;
        let start = j;
        while j < bytes.len() && ident(bytes[j]) {
            j += 1;
        }
        if j > start {
            found.push((line_at(blanked, at), "std::$"));
            return Some(j);
        }
    }
    let (kind, next) = banned_std(bytes, k)?;
    found.push((line_at(blanked, at), kind));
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
    let mut segment = true;
    while i < bytes.len() && depth > 0 {
        let byte = bytes[i];
        if byte == b'{' {
            depth += 1;
            i += 1;
            continue;
        }
        if byte == b'}' {
            depth -= 1;
            if depth == 1 {
                segment = false;
            }
            i += 1;
            continue;
        }
        if byte.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if byte == b',' && depth == 1 {
            segment = true;
            i += 1;
            continue;
        }
        if depth != 1 || !segment {
            i += 1;
            continue;
        }
        if byte == b'*' {
            found.push((line_at(blanked, i), "std::*"));
            segment = false;
            i += 1;
            continue;
        }
        if let Some((kind, next)) = banned_std(bytes, i) {
            found.push((line_at(blanked, i), kind));
            segment = false;
            i = next;
            continue;
        }
        i = skip_name(bytes, i);
        segment = false;
    }
    i
}

fn skip_name(bytes: &[u8], i: usize) -> usize {
    let mut k = i;
    if bytes[k..].starts_with(b"r#") {
        k += 2;
    }
    let start = k;
    while k < bytes.len() && ident(bytes[k]) {
        k += 1;
    }
    if k == start { i + 1 } else { k }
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

fn std_aliases(bytes: &[u8], prior: &[Vec<u8>]) -> Vec<Vec<u8>> {
    let mut aliases = prior.to_vec();
    collect_introductions(bytes, &mut aliases);
    loop {
        let before = aliases.len();
        let known = aliases.clone();
        note_renames(bytes, &known, &mut aliases);
        if aliases.len() == before {
            break;
        }
    }
    aliases
}

fn collect_introductions(bytes: &[u8], aliases: &mut Vec<Vec<u8>>) {
    let mut i = 0;
    while i < bytes.len() {
        if at_boundary(bytes, i) && word_at(bytes, i, b"use") {
            if let Some(after) = std_introduced(bytes, skip_ws(bytes, i + 3)) {
                note_std_binding(bytes, after, aliases);
            }
        } else if at_boundary(bytes, i) && word_at(bytes, i, b"extern") {
            let crate_at = skip_ws(bytes, i + 6);
            if word_at(bytes, crate_at, b"crate")
                && let Some(after) = std_introduced(bytes, skip_ws(bytes, crate_at + 5))
            {
                note_std_binding(bytes, after, aliases);
            }
        }
        i += 1;
    }
}

fn note_renames(bytes: &[u8], known: &[Vec<u8>], aliases: &mut Vec<Vec<u8>>) {
    let mut i = 0;
    while i < bytes.len() {
        if at_boundary(bytes, i) && word_at(bytes, i, b"use") {
            let after = skip_ws(bytes, i + 3);
            if let Some(at) = alias_introduced(bytes, after, known) {
                note_std_binding(bytes, at, aliases);
            } else if let Some(open) = qualifier_group(bytes, after) {
                note_alias_group(bytes, open, known, aliases);
            }
        }
        i += 1;
    }
}

fn alias_introduced(bytes: &[u8], i: usize, known: &[Vec<u8>]) -> Option<usize> {
    let mut k = skip_colons(bytes, i);
    let mut rooted = false;
    loop {
        if !at_boundary(bytes, k) {
            return None;
        }
        if let Some(width) = known.iter().find_map(|name| alias_width(bytes, k, name)) {
            return Some(k + width);
        }
        if let Some(width) = qualifier_width(bytes, k) {
            rooted = true;
            k = skip_ws(bytes, k + width);
        } else if rooted {
            let width = ident_width(bytes, k)?;
            k = skip_ws(bytes, k + width);
        } else {
            return None;
        }
        if bytes.get(k..).is_some_and(|rest| rest.starts_with(b"::")) {
            k = skip_ws(bytes, k + 2);
            continue;
        }
        return None;
    }
}

fn qualifier_width(bytes: &[u8], i: usize) -> Option<usize> {
    for word in [b"super".as_slice(), b"crate".as_slice(), b"self".as_slice()] {
        if word_at(bytes, i, word) {
            return Some(word.len());
        }
    }
    None
}

fn qualifier_group(bytes: &[u8], i: usize) -> Option<usize> {
    let mut k = skip_colons(bytes, i);
    let mut rooted = false;
    loop {
        if !at_boundary(bytes, k) {
            return None;
        }
        if let Some(width) = qualifier_width(bytes, k) {
            rooted = true;
            k = skip_ws(bytes, k + width);
        } else if rooted {
            let width = ident_width(bytes, k)?;
            k = skip_ws(bytes, k + width);
        } else {
            return None;
        }
        if !bytes.get(k..).is_some_and(|rest| rest.starts_with(b"::")) {
            return None;
        }
        k = skip_ws(bytes, k + 2);
        if bytes.get(k) == Some(&b'{') {
            return Some(k);
        }
    }
}

fn skip_colons(bytes: &[u8], i: usize) -> usize {
    let k = skip_ws(bytes, i);
    if bytes.get(k..).is_some_and(|rest| rest.starts_with(b"::")) {
        skip_ws(bytes, k + 2)
    } else {
        k
    }
}

fn ident_width(bytes: &[u8], i: usize) -> Option<usize> {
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
    (k > start).then_some(k - i)
}

fn note_alias_group(bytes: &[u8], open: usize, known: &[Vec<u8>], aliases: &mut Vec<Vec<u8>>) {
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
                if depth == 1
                    && let Some(width) = known.iter().find_map(|name| alias_width(bytes, i, name))
                {
                    note_std_binding(bytes, i + width, aliases);
                }
                i += 1;
            }
        }
    }
}

fn pasted_dollar(
    bytes: &[u8],
    i: usize,
    blanked: &str,
    invoked: bool,
    found: &mut Vec<(usize, &'static str)>,
) -> Option<usize> {
    if !invoked || !(at_boundary(bytes, i) && bytes.get(i) == Some(&b'$')) {
        return None;
    }
    let mut k = i + 1;
    let start = k;
    while k < bytes.len() && ident(bytes[k]) {
        k += 1;
    }
    if k == start {
        return None;
    }
    k = skip_ws(bytes, k);
    if !bytes.get(k..).is_some_and(|rest| rest.starts_with(b"::")) {
        return None;
    }
    k = skip_ws(bytes, k + 2);
    let (kind, next) = banned_std(bytes, k)?;
    found.push((line_at(blanked, i), kind));
    Some(next)
}

pub(crate) fn std_introduced(bytes: &[u8], i: usize) -> Option<usize> {
    let mut k = i;
    if bytes[k..].starts_with(b"::") {
        k = skip_ws(bytes, k + 2);
    }
    if !at_boundary(bytes, k) {
        return None;
    }
    if bytes[k..].starts_with(b"r#") {
        k += 2;
    }
    word_at(bytes, k, b"std").then_some(k + 3)
}

pub(crate) fn note_std_binding(bytes: &[u8], after_std: usize, aliases: &mut Vec<Vec<u8>>) {
    let mut k = skip_ws(bytes, after_std);
    if k < bytes.len() && word_at(bytes, k, b"as") {
        note_alias(bytes, k, aliases);
        return;
    }
    if bytes.get(k..).is_some_and(|rest| rest.starts_with(b"::")) {
        k = skip_ws(bytes, k + 2);
        if bytes.get(k) == Some(&b'{') {
            note_self_aliases(bytes, k, aliases);
        } else if at_boundary(bytes, k) && word_at(bytes, k, b"self") {
            note_alias(bytes, skip_ws(bytes, k + 4), aliases);
        }
        return;
    }
    let mut start = after_std;
    while start > 0 && ident(bytes[start - 1]) {
        start -= 1;
    }
    if start < after_std && &bytes[start..after_std] != b"std" {
        let name = bytes[start..after_std].to_vec();
        if !aliases.iter().any(|have| have == &name) {
            aliases.push(name);
        }
    }
}

fn note_self_aliases(bytes: &[u8], open: usize, aliases: &mut Vec<Vec<u8>>) {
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
                if depth == 1 && at_boundary(bytes, i) && word_at(bytes, i, b"self") {
                    note_alias(bytes, skip_ws(bytes, i + 4), aliases);
                }
                i += 1;
            }
        }
    }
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
        let name = bytes[name..end].to_vec();
        if !aliases.iter().any(|have| have == &name) {
            aliases.push(name);
        }
    }
}

fn line_at(text: &str, index: usize) -> usize {
    text[..index.min(text.len())]
        .bytes()
        .filter(|byte| *byte == b'\n')
        .count()
        + 1
}
