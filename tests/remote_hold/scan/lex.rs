fn ident_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

pub(super) fn ident_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_'
}

pub(super) fn boundary_before(bytes: &[u8], index: usize) -> bool {
    index == 0 || !ident_byte(bytes[index - 1])
}

pub(super) fn boundary_after(bytes: &[u8], index: usize) -> bool {
    index >= bytes.len() || !ident_byte(bytes[index])
}

pub(super) fn word(bytes: &[u8], index: usize, text: &[u8]) -> bool {
    boundary_before(bytes, index)
        && bytes
            .get(index..)
            .is_some_and(|rest| rest.starts_with(text))
        && boundary_after(bytes, index + text.len())
}

pub(super) fn trivia(bytes: &[u8], mut index: usize) -> usize {
    loop {
        while bytes
            .get(index)
            .is_some_and(|byte| byte.is_ascii_whitespace())
        {
            index += 1;
        }
        let Some(next) = comment_at(bytes, index) else {
            return index;
        };
        index = next;
    }
}

fn comment_at(bytes: &[u8], index: usize) -> Option<usize> {
    if bytes
        .get(index..)
        .is_some_and(|rest| rest.starts_with(b"//"))
    {
        return Some(
            bytes[index..]
                .iter()
                .position(|byte| *byte == b'\n')
                .map_or(bytes.len(), |pos| index + pos + 1),
        );
    }
    if bytes
        .get(index..)
        .is_some_and(|rest| rest.starts_with(b"/*"))
    {
        return Some(block_end(bytes, index));
    }
    None
}

fn block_end(bytes: &[u8], index: usize) -> usize {
    let mut depth = 1i32;
    let mut cursor = index + 2;
    while cursor + 1 < bytes.len() {
        if bytes[cursor] == b'/' && bytes[cursor + 1] == b'*' {
            depth += 1;
            cursor += 2;
            continue;
        }
        if bytes[cursor] == b'*' && bytes[cursor + 1] == b'/' {
            depth -= 1;
            cursor += 2;
            if depth == 0 {
                return cursor;
            }
            continue;
        }
        cursor += 1;
    }
    bytes.len()
}

pub(super) fn rewind_trivia(bytes: &[u8], mut index: usize) -> usize {
    loop {
        let before = index;
        while index > 0 && bytes[index - 1].is_ascii_whitespace() {
            index -= 1;
        }
        if let Some(next) = rewind_comment(bytes, index)
            && next < index
        {
            index = next;
        }
        if index == before {
            return index;
        }
    }
}

fn rewind_comment(bytes: &[u8], index: usize) -> Option<usize> {
    if index >= 2 && bytes[index - 2] == b'*' && bytes[index - 1] == b'/' {
        let mut depth = 1i32;
        let mut cursor = index - 2;
        while cursor > 0 {
            cursor -= 1;
            if bytes[cursor] == b'/' && bytes.get(cursor + 1) == Some(&b'*') {
                depth -= 1;
                if depth == 0 {
                    return Some(cursor);
                }
            } else if bytes[cursor] == b'*' && bytes.get(cursor + 1) == Some(&b'/') {
                depth += 1;
            }
        }
        return None;
    }
    let mut start = index;
    while start > 0 && bytes[start - 1] != b'\n' {
        start -= 1;
    }
    let mut text = start;
    while text < index && bytes[text].is_ascii_whitespace() {
        text += 1;
    }
    (text + 1 < index && bytes[text] == b'/' && bytes[text + 1] == b'/').then_some(start)
}

pub(super) fn raw_ident(bytes: &[u8], index: usize) -> Option<(&[u8], usize)> {
    if !boundary_before(bytes, index) {
        return None;
    }
    let mut cursor = index;
    if bytes
        .get(cursor..)
        .is_some_and(|rest| rest.starts_with(b"r#"))
    {
        cursor += 2;
    }
    if !bytes.get(cursor).is_some_and(|byte| ident_start(*byte)) {
        return None;
    }
    let start = cursor;
    cursor += 1;
    while bytes.get(cursor).is_some_and(|byte| ident_byte(*byte)) {
        cursor += 1;
    }
    Some((&bytes[start..cursor], cursor))
}

fn ident_ending(bytes: &[u8], end: usize) -> Option<(Vec<u8>, usize)> {
    let mut start = end;
    while start > 0 && ident_byte(bytes[start - 1]) {
        start -= 1;
    }
    if start == end
        || !bytes.get(start).is_some_and(|byte| ident_start(*byte))
        || !boundary_before(bytes, start)
    {
        return None;
    }
    let mut token = start;
    if token >= 2 && &bytes[token - 2..token] == b"r#" && boundary_before(bytes, token - 2) {
        token -= 2;
    }
    Some((bytes[start..end].to_vec(), token))
}

pub(super) fn read_path(bytes: &[u8], index: usize) -> Option<(Vec<Vec<u8>>, usize)> {
    let mut cursor = trivia(bytes, index);
    if bytes
        .get(cursor..)
        .is_some_and(|rest| rest.starts_with(b"::"))
    {
        cursor = trivia(bytes, cursor + 2);
    }
    let mut segs = Vec::new();
    loop {
        let (name, next) = raw_ident(bytes, cursor)?;
        segs.push(name.to_vec());
        cursor = trivia(bytes, next);
        if bytes
            .get(cursor..)
            .is_some_and(|rest| rest.starts_with(b"::"))
        {
            let next = trivia(bytes, cursor + 2);
            if raw_ident(bytes, next).is_some() {
                cursor = next;
                continue;
            }
        }
        return Some((segs, cursor));
    }
}

pub(super) fn path_ending(bytes: &[u8], delim: usize) -> Option<(Vec<Vec<u8>>, usize)> {
    let mut end = rewind_trivia(bytes, delim);
    let mut segs = Vec::new();
    loop {
        let (name, start) = ident_ending(bytes, end)?;
        segs.push(name);
        let before = rewind_trivia(bytes, start);
        if before >= 2 && &bytes[before - 2..before] == b"::" {
            end = rewind_trivia(bytes, before - 2);
            continue;
        }
        segs.reverse();
        return Some((segs, start));
    }
}

pub(super) fn noise(bytes: &[u8], index: usize) -> Option<usize> {
    if let Some(end) = comment_at(bytes, index) {
        return Some(end);
    }
    if boundary_before(bytes, index) {
        for prefix in [b"br".as_slice(), b"cr".as_slice(), b"r".as_slice()] {
            if let Some(end) = raw_string(bytes, index, prefix) {
                return Some(end);
            }
        }
        if bytes
            .get(index..)
            .is_some_and(|rest| rest.starts_with(b"b\"") || rest.starts_with(b"c\""))
        {
            return cooked(bytes, index + 1);
        }
        if bytes
            .get(index..)
            .is_some_and(|rest| rest.starts_with(b"b'"))
        {
            return char_end(bytes, index + 1);
        }
    }
    match bytes.get(index) {
        Some(b'"') => cooked(bytes, index),
        Some(b'\'') => char_end(bytes, index),
        _ => None,
    }
}

fn raw_string(bytes: &[u8], index: usize, prefix: &[u8]) -> Option<usize> {
    if !bytes
        .get(index..)
        .is_some_and(|rest| rest.starts_with(prefix))
    {
        return None;
    }
    let mut cursor = index + prefix.len();
    let mut hashes = 0usize;
    while bytes.get(cursor) == Some(&b'#') {
        hashes += 1;
        cursor += 1;
    }
    if bytes.get(cursor) != Some(&b'"') {
        return None;
    }
    cursor += 1;
    while cursor < bytes.len() {
        if bytes[cursor] == b'"'
            && (0..hashes).all(|slot| bytes.get(cursor + 1 + slot) == Some(&b'#'))
        {
            return Some(cursor + 1 + hashes);
        }
        cursor += 1;
    }
    Some(bytes.len())
}

fn cooked(bytes: &[u8], index: usize) -> Option<usize> {
    if bytes.get(index) != Some(&b'"') {
        return None;
    }
    let mut cursor = index + 1;
    while cursor < bytes.len() {
        if bytes[cursor] == b'\\' {
            cursor += 2;
            continue;
        }
        if bytes[cursor] == b'"' {
            return Some(cursor + 1);
        }
        cursor += 1;
    }
    Some(bytes.len())
}

fn char_end(bytes: &[u8], index: usize) -> Option<usize> {
    if bytes.get(index) != Some(&b'\'') {
        return None;
    }
    let mut cursor = index + 1;
    if bytes.get(cursor) == Some(&b'\\') {
        cursor += 2;
        return (bytes.get(cursor) == Some(&b'\'')).then_some(cursor + 1);
    }
    (bytes
        .get(cursor)
        .is_some_and(|byte| *byte != b'\'' && *byte != b'\n')
        && bytes.get(cursor + 1) == Some(&b'\''))
    .then_some(cursor + 2)
}

pub(super) fn skip_delim(bytes: &[u8], index: usize) -> Option<usize> {
    let open = *bytes.get(index)?;
    let close = match open {
        b'(' => b')',
        b'<' => b'>',
        b'[' => b']',
        b'{' => b'}',
        _ => return None,
    };
    let mut depth = 1i32;
    let mut cursor = index + 1;
    while cursor < bytes.len() {
        if let Some(next) = noise(bytes, cursor) {
            cursor = next;
            continue;
        }
        if bytes[cursor] == open {
            depth += 1;
            cursor += 1;
            continue;
        }
        if bytes[cursor] == close && !(close == b'>' && cursor > 0 && bytes[cursor - 1] == b'-') {
            depth -= 1;
            cursor += 1;
            if depth == 0 {
                return Some(cursor);
            }
            continue;
        }
        if matches!(bytes[cursor], b'(' | b'<' | b'[' | b'{') {
            cursor = skip_delim(bytes, cursor)?;
            continue;
        }
        cursor += 1;
    }
    None
}

pub(super) fn skip_semi(bytes: &[u8], mut index: usize) -> usize {
    let mut depth = 0i32;
    while index < bytes.len() {
        if let Some(next) = noise(bytes, index) {
            index = next;
            continue;
        }
        match bytes[index] {
            b'{' | b'(' | b'[' => depth += 1,
            b'}' | b')' | b']' => depth -= 1,
            b';' if depth <= 0 => return index + 1,
            _ => {}
        }
        index += 1;
    }
    index
}

pub(super) fn is_pub(bytes: &[u8], item: usize) -> bool {
    let mut index = item;
    while index > 0 && bytes[index - 1].is_ascii_whitespace() {
        index -= 1;
    }
    index >= 3
        && &bytes[index - 3..index] == b"pub"
        && boundary_before(bytes, index - 3)
        && bytes.get(index) != Some(&b'(')
}

pub(super) fn exported(bytes: &[u8], item: usize, depth: i32) -> bool {
    depth == 0 && is_pub(bytes, item)
}

pub(super) fn skip_refs(bytes: &[u8], mut index: usize) -> usize {
    loop {
        index = trivia(bytes, index);
        if bytes.get(index) != Some(&b'&') && bytes.get(index) != Some(&b'*') {
            return index;
        }
        index = trivia(bytes, index + 1);
        if bytes.get(index) == Some(&b'\'') {
            index += 1;
            if let Some((_, next)) = raw_ident(bytes, index) {
                index = next;
            }
        }
    }
}
