use super::{at_boundary, ident, skip_ws, word_at};

pub(crate) fn paste_macros(blanked: &str) -> Vec<Vec<u8>> {
    let bytes = blanked.as_bytes();
    let mut names = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if at_boundary(bytes, i)
            && word_at(bytes, i, b"macro_rules")
            && let Some((name, next)) = defined_paste(bytes, i)
        {
            if let Some(name) = name
                && !names.iter().any(|have| have == &name)
            {
                names.push(name);
            }
            i = next.max(i + 1);
            continue;
        }
        i += 1;
    }
    names
}

pub(crate) fn std_invoked(blanked: &str, pastes: &[Vec<u8>]) -> bool {
    if pastes.is_empty() {
        return false;
    }
    let bytes = blanked.as_bytes();
    let mut i = 1;
    while i < bytes.len() {
        if bytes[i] == b'!' && ident(bytes[i - 1]) && call_uses_std(bytes, i, pastes) {
            return true;
        }
        i += 1;
    }
    false
}

fn defined_paste(bytes: &[u8], at: usize) -> Option<(Option<Vec<u8>>, usize)> {
    let mut k = skip_ws(bytes, at + b"macro_rules".len());
    if bytes.get(k) != Some(&b'!') {
        return None;
    }
    k = skip_ws(bytes, k + 1);
    let (name, mut k) = read_ident(bytes, k)?;
    k = skip_ws(bytes, k);
    let open = *bytes.get(k)?;
    let close = match open {
        b'(' => b')',
        b'{' => b'}',
        b'[' => b']',
        _ => return None,
    };
    let end = group_end(bytes, k, open, close);
    let body_end = if end > k && bytes.get(end - 1) == Some(&close) {
        end - 1
    } else {
        end
    };
    let matched = pastes_banned(&bytes[k + 1..body_end]).then_some(name);
    Some((matched, end))
}

fn read_ident(bytes: &[u8], i: usize) -> Option<(Vec<u8>, usize)> {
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
    (k > start).then_some((bytes[start..k].to_vec(), k))
}

fn group_end(bytes: &[u8], open: usize, open_byte: u8, close: u8) -> usize {
    let mut depth = 1i32;
    let mut i = open + 1;
    while i < bytes.len() {
        if bytes[i] == open_byte {
            depth += 1;
        } else if bytes[i] == close {
            depth -= 1;
            if depth == 0 {
                return i + 1;
            }
        }
        i += 1;
    }
    bytes.len()
}

fn pastes_banned(body: &[u8]) -> bool {
    let mut i = 0;
    while i < body.len() {
        if at_boundary(body, i) && body[i] == b'$' {
            let mut k = i + 1;
            let start = k;
            while k < body.len() && ident(body[k]) {
                k += 1;
            }
            if k > start {
                k = skip_ws(body, k);
                if body.get(k..).is_some_and(|rest| rest.starts_with(b"::")) {
                    k = skip_ws(body, k + 2);
                    if banned_tail(body, k) {
                        return true;
                    }
                }
            }
        }
        i += 1;
    }
    false
}

fn banned_tail(bytes: &[u8], i: usize) -> bool {
    if i >= bytes.len() || !at_boundary(bytes, i) {
        return false;
    }
    let start = if bytes[i..].starts_with(b"r#") {
        i + 2
    } else {
        i
    };
    word_at(bytes, start, b"fs") || word_at(bytes, start, b"env")
}

fn call_uses_std(bytes: &[u8], bang: usize, pastes: &[Vec<u8>]) -> bool {
    let Some(name) = ident_ending(bytes, bang) else {
        return false;
    };
    if !pastes.iter().any(|have| have.as_slice() == name) {
        return false;
    }
    let mut k = skip_ws(bytes, bang + 1);
    let Some(open) = bytes.get(k) else {
        return false;
    };
    if *open != b'(' && *open != b'{' && *open != b'[' {
        return false;
    }
    k = skip_ws(bytes, k + 1);
    if bytes.get(k..).is_some_and(|rest| rest.starts_with(b"::")) {
        k = skip_ws(bytes, k + 2);
    }
    if bytes.get(k..).is_some_and(|rest| rest.starts_with(b"r#")) {
        k += 2;
    }
    k < bytes.len() && word_at(bytes, k, b"std")
}

fn ident_ending(bytes: &[u8], end: usize) -> Option<&[u8]> {
    let mut start = end;
    while start > 0 && ident(bytes[start - 1]) {
        start -= 1;
    }
    (start < end).then_some(&bytes[start..end])
}
