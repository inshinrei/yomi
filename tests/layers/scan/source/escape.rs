use super::{at_boundary, noise_end, skip_ws, word_at};

pub(crate) fn escape_hits(original: &str, file_rel: &str, crate_dir: &str) -> Vec<(usize, String)> {
    let bytes = original.as_bytes();
    let mut found = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\n' {
            i += 1;
            continue;
        }
        if at_boundary(bytes, i) && bytes[i..].starts_with(b"include!") {
            let (msg, next) = take_include(bytes, i, file_rel, crate_dir);
            if let Some(msg) = msg {
                found.push((line_no(original, i), msg));
            }
            i = next.max(i + 1);
            continue;
        }
        if bytes[i] == b'#'
            && let Some((hits, next)) = take_attr(original, bytes, i, file_rel, crate_dir)
        {
            found.extend(hits);
            i = next.max(i + 1);
            continue;
        }
        if let Some(end) = noise_end(bytes, i)
            && end > i
        {
            i = end;
            continue;
        }
        i += 1;
    }
    found
}

fn line_no(text: &str, index: usize) -> usize {
    let index = index.min(text.len());
    text[..index].bytes().filter(|byte| *byte == b'\n').count() + 1
}

fn take_include(
    bytes: &[u8],
    i: usize,
    file_rel: &str,
    crate_dir: &str,
) -> (Option<String>, usize) {
    let kw = b"include!";
    let mut j = skip_ws(bytes, i + kw.len());
    if bytes.get(j) != Some(&b'(') {
        return (Some("include target not a literal".to_string()), j);
    }
    j = skip_ws(bytes, j + 1);
    if let Some((text, end)) = parse_lit(bytes, j) {
        let msg = outside(file_rel, &text, crate_dir).then(|| "include outside crate".to_string());
        return (msg, end);
    }
    (Some("include target not a literal".to_string()), j)
}

fn take_attr(
    original: &str,
    bytes: &[u8],
    i: usize,
    file_rel: &str,
    crate_dir: &str,
) -> Option<(Vec<(usize, String)>, usize)> {
    let mut j = skip_ws(bytes, i + 1);
    if bytes.get(j) == Some(&b'!') {
        j = skip_ws(bytes, j + 1);
    }
    if bytes.get(j) != Some(&b'[') {
        return None;
    }
    let open = j;
    let close = attr_end(bytes, open);
    let hits = attr_body_hits(original, bytes, open + 1, close, file_rel, crate_dir);
    let next = if close < bytes.len() {
        close + 1
    } else {
        bytes.len()
    };
    Some((hits, next))
}

fn attr_end(bytes: &[u8], open_bracket: usize) -> usize {
    let mut depth = 1i32;
    let mut j = open_bracket + 1;
    while j < bytes.len() {
        if let Some(end) = noise_end(bytes, j)
            && end > j
        {
            j = end;
            continue;
        }
        match bytes[j] {
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    return j;
                }
            }
            _ => {}
        }
        j += 1;
    }
    bytes.len()
}

fn attr_body_hits(
    original: &str,
    bytes: &[u8],
    start: usize,
    end: usize,
    file_rel: &str,
    crate_dir: &str,
) -> Vec<(usize, String)> {
    let mut hits = Vec::new();
    let mut i = start;
    while i < end {
        if bytes[i] == b'\n' {
            i += 1;
            continue;
        }
        if at_boundary(bytes, i) && bytes[i..].starts_with(b"include!") {
            let (msg, next) = take_include(bytes, i, file_rel, crate_dir);
            if let Some(msg) = msg {
                hits.push((line_no(original, i), msg));
            }
            i = next.max(i + 1);
            continue;
        }
        if at_boundary(bytes, i) && word_at(bytes, i, b"path") {
            let mut j = skip_ws(bytes, i + 4);
            if bytes.get(j) == Some(&b'=') {
                j = skip_ws(bytes, j + 1);
                if let Some((text, next)) = parse_lit(bytes, j) {
                    if outside(file_rel, &text, crate_dir) {
                        hits.push((line_no(original, i), "path outside crate".to_string()));
                    }
                    i = next.max(i + 1);
                    continue;
                }
                hits.push((
                    line_no(original, i),
                    "path target not a literal".to_string(),
                ));
                i = j.max(i + 1);
                continue;
            }
        }
        if let Some(next) = noise_end(bytes, i)
            && next > i
        {
            i = next;
            continue;
        }
        i += 1;
    }
    hits
}

fn parse_lit(bytes: &[u8], i: usize) -> Option<(String, usize)> {
    if let Some(hit) = read_raw(bytes, i) {
        return Some(hit);
    }
    if at_boundary(bytes, i) && (bytes[i..].starts_with(b"b\"") || bytes[i..].starts_with(b"c\"")) {
        return read_cooked(bytes, i + 1);
    }
    if bytes.get(i) == Some(&b'"') {
        return read_cooked(bytes, i);
    }
    None
}

fn read_raw(bytes: &[u8], i: usize) -> Option<(String, usize)> {
    if !at_boundary(bytes, i) {
        return None;
    }
    let prefix = [b"br".as_slice(), b"cr".as_slice(), b"r".as_slice()]
        .into_iter()
        .find(|prefix| bytes[i..].starts_with(prefix))?;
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
    let content = j;
    while j < bytes.len() {
        if bytes[j] == b'"' && (0..hashes).all(|n| bytes.get(j + 1 + n) == Some(&b'#')) {
            let text = String::from_utf8_lossy(&bytes[content..j]).into_owned();
            return Some((text, j + 1 + hashes));
        }
        j += 1;
    }
    None
}

fn read_cooked(bytes: &[u8], quote_at: usize) -> Option<(String, usize)> {
    if bytes.get(quote_at) != Some(&b'"') {
        return None;
    }
    let mut out = String::new();
    let mut j = quote_at + 1;
    while j < bytes.len() {
        if bytes[j] == b'\\' {
            j += 1;
            let esc = *bytes.get(j)?;
            out.push(match esc {
                b'n' => '\n',
                b'r' => '\r',
                b't' => '\t',
                b'0' => '\0',
                b'\\' => '\\',
                b'\'' => '\'',
                b'"' => '"',
                other => other as char,
            });
            j += 1;
            continue;
        }
        if bytes[j] == b'"' {
            return Some((out, j + 1));
        }
        out.push(bytes[j] as char);
        j += 1;
    }
    None
}

fn outside(file_rel: &str, target: &str, crate_dir: &str) -> bool {
    if target.starts_with('/') {
        return true;
    }
    let parent = match file_rel.rfind('/') {
        Some(index) => &file_rel[..index],
        None => "",
    };
    let joined = if parent.is_empty() {
        target.to_string()
    } else {
        format!("{parent}/{target}")
    };
    let normal = normalize(&joined);
    if normal.is_empty() {
        return !crate_dir.is_empty();
    }
    if normal == ".." || normal.starts_with("../") {
        return true;
    }
    if crate_dir.is_empty() {
        return false;
    }
    normal != crate_dir && !normal.starts_with(&format!("{crate_dir}/"))
}

fn normalize(path: &str) -> String {
    let mut stack = Vec::new();
    for part in path.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            match stack.last().copied() {
                Some("..") | None => stack.push(".."),
                Some(_) => {
                    stack.pop();
                }
            }
            continue;
        }
        stack.push(part);
    }
    stack.join("/")
}
