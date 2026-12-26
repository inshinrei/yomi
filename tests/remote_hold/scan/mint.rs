use super::lex::{
    boundary_before, ident_start, noise, path_ending, read_path, rewind_trivia, trivia, word,
};
use super::{Bag, is_type, lookup_call};

pub(super) fn file_mints(bytes: &[u8], bags: &[Bag], k: usize) -> bool {
    let mut index = 0;
    while index < bytes.len() {
        if let Some(next) = noise(bytes, index) {
            index = next;
            continue;
        }
        if bytes[index] == b'<' && ufcs_mints(bytes, index, bags, k) {
            return true;
        }
        if boundary_before(bytes, index)
            && (bytes.get(index).is_some_and(|byte| ident_start(*byte))
                || bytes
                    .get(index..)
                    .is_some_and(|rest| rest.starts_with(b"r#")))
            && (ctor_mints(bytes, index, bags, k) || value_mints(bytes, index, bags, k))
        {
            return true;
        }
        if word(bytes, index, b"Default") && typed_default(bytes, index, bags, k) {
            return true;
        }
        index += 1;
    }
    false
}

fn ctor_mints(bytes: &[u8], index: usize, bags: &[Bag], k: usize) -> bool {
    let Some((path, _)) = read_path(bytes, index) else {
        return false;
    };
    let Some((last, head)) = path.split_last() else {
        return false;
    };
    (last.as_slice() == b"new" || last.as_slice() == b"default")
        && !head.is_empty()
        && is_type(bags, k, head)
}

fn value_mints(bytes: &[u8], index: usize, bags: &[Bag], k: usize) -> bool {
    let Some((path, end)) = read_path(bytes, index) else {
        return false;
    };
    let Some(call) = lookup_call(bags, k, &path) else {
        return false;
    };
    !call || bytes.get(trivia(bytes, end)) == Some(&b'(')
}

fn ufcs_mints(bytes: &[u8], index: usize, bags: &[Bag], k: usize) -> bool {
    let mut cursor = trivia(bytes, index + 1);
    let Some((path, next)) = read_path(bytes, cursor) else {
        return false;
    };
    cursor = trivia(bytes, next);
    if word(bytes, cursor, b"as") {
        cursor = trivia(bytes, cursor + 2);
        if !word(bytes, cursor, b"Default") {
            return false;
        }
        cursor = trivia(bytes, cursor + b"Default".len());
        if bytes.get(cursor) != Some(&b'>') {
            return false;
        }
        cursor = trivia(bytes, cursor + 1);
        if !bytes
            .get(cursor..)
            .is_some_and(|rest| rest.starts_with(b"::"))
        {
            return false;
        }
        cursor = trivia(bytes, cursor + 2);
        return word(bytes, cursor, b"default") && is_type(bags, k, &path);
    }
    if bytes.get(cursor) != Some(&b'>') {
        return false;
    }
    cursor = trivia(bytes, cursor + 1);
    if !bytes
        .get(cursor..)
        .is_some_and(|rest| rest.starts_with(b"::"))
    {
        return false;
    }
    cursor = trivia(bytes, cursor + 2);
    (word(bytes, cursor, b"new") || word(bytes, cursor, b"default")) && is_type(bags, k, &path)
}

fn typed_default(bytes: &[u8], index: usize, bags: &[Bag], k: usize) -> bool {
    let mut cursor = trivia(bytes, index + b"Default".len());
    if !bytes
        .get(cursor..)
        .is_some_and(|rest| rest.starts_with(b"::"))
    {
        return false;
    }
    cursor = trivia(bytes, cursor + 2);
    if !word(bytes, cursor, b"default") {
        return false;
    }
    let mut end = rewind_trivia(bytes, index);
    if end >= 6 && &bytes[end - 6..end] == b"return" && boundary_before(bytes, end - 6) {
        end = rewind_trivia(bytes, end - 6);
    }
    if end > 0 && bytes[end - 1] == b'=' {
        return ascribed(bytes, end - 1, bags, k);
    }
    if end > 0 && bytes[end - 1] == b'{' {
        return returned(bytes, end - 1, bags, k);
    }
    false
}

fn ascribed(bytes: &[u8], eq: usize, bags: &[Bag], k: usize) -> bool {
    let Some((path, start)) = path_ending(bytes, eq) else {
        return false;
    };
    let colon = rewind_trivia(bytes, start);
    colon > 0 && bytes[colon - 1] == b':' && is_type(bags, k, &path)
}

fn returned(bytes: &[u8], brace: usize, bags: &[Bag], k: usize) -> bool {
    let Some((path, start)) = path_ending(bytes, brace) else {
        return false;
    };
    let arrow = rewind_trivia(bytes, start);
    arrow >= 2 && &bytes[arrow - 2..arrow] == b"->" && is_type(bags, k, &path)
}
