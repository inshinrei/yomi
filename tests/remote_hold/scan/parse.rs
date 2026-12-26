use super::lex::{
    boundary_before, exported, is_pub, noise, raw_ident, read_path, skip_delim, skip_refs,
    skip_semi, trivia, word,
};
use super::{Found, Invoke, MacBind, TypeBind, UseBind, ValueBind};

pub(super) fn harvest(bytes: &[u8], k: usize, found: &mut Found) {
    let mut index = 0;
    let mut depth = 0i32;
    while index < bytes.len() {
        if let Some(next) = noise(bytes, index) {
            index = next;
            continue;
        }
        match bytes[index] {
            b'{' => {
                depth += 1;
                index += 1;
                continue;
            }
            b'}' => {
                depth = depth.saturating_sub(1);
                index += 1;
                continue;
            }
            _ => {}
        }
        if word(bytes, index, b"macro_rules") {
            index =
                take_macro(bytes, index, k, found).map_or(index + 1, |next| next.max(index + 1));
            continue;
        }
        if word(bytes, index, b"type") {
            index = take_type(bytes, index, k, depth, found)
                .map_or(index + 1, |next| next.max(index + 1));
            continue;
        }
        if word(bytes, index, b"use") {
            index = take_use(bytes, index, k, depth, found)
                .unwrap_or_else(|| skip_semi(bytes, index))
                .max(index + 1);
            continue;
        }
        if word(bytes, index, b"const") {
            let next = trivia(bytes, index + 5);
            if word(bytes, next, b"fn") {
                index = next;
                continue;
            }
            index = take_value(bytes, index, k, depth, found)
                .map_or(index + 1, |next| next.max(index + 1));
            continue;
        }
        if word(bytes, index, b"static") || word(bytes, index, b"fn") {
            index = take_value(bytes, index, k, depth, found)
                .map_or(index + 1, |next| next.max(index + 1));
            continue;
        }
        if let Some(next) = take_invoke(bytes, index, k, depth, found) {
            index = next.max(index + 1);
            continue;
        }
        index += 1;
    }
}

fn take_type(bytes: &[u8], index: usize, k: usize, depth: i32, found: &mut Found) -> Option<usize> {
    let export = exported(bytes, index, depth);
    let mut cursor = trivia(bytes, index + 4);
    let (name, next) = raw_ident(bytes, cursor)?;
    let name = name.to_vec();
    cursor = trivia(bytes, next);
    if bytes.get(cursor) == Some(&b'<') {
        cursor = trivia(bytes, skip_delim(bytes, cursor)?);
    }
    if bytes.get(cursor) != Some(&b'=') {
        return None;
    }
    let (rhs, next) = read_path(bytes, trivia(bytes, cursor + 1))?;
    found.types.push(TypeBind {
        k,
        name,
        rhs,
        export,
    });
    Some(next)
}

fn take_value(
    bytes: &[u8],
    index: usize,
    k: usize,
    depth: i32,
    found: &mut Found,
) -> Option<usize> {
    let export = exported(bytes, index, depth);
    let function = word(bytes, index, b"fn");
    let mut cursor = trivia(
        bytes,
        index
            + if function {
                2
            } else if word(bytes, index, b"static") {
                6
            } else {
                5
            },
    );
    if !function && word(bytes, cursor, b"mut") {
        cursor = trivia(bytes, cursor + 3);
    }
    let (name, next) = raw_ident(bytes, cursor)?;
    let name = name.to_vec();
    cursor = trivia(bytes, next);
    if function && bytes.get(cursor) == Some(&b'<') {
        cursor = trivia(bytes, skip_delim(bytes, cursor)?);
    }
    if function {
        if bytes.get(cursor) != Some(&b'(') {
            return None;
        }
        cursor = trivia(bytes, skip_delim(bytes, cursor)?);
        if !bytes
            .get(cursor..)
            .is_some_and(|rest| rest.starts_with(b"->"))
        {
            return None;
        }
        cursor = trivia(bytes, cursor + 2);
    } else {
        if bytes.get(cursor) != Some(&b':') {
            return None;
        }
        cursor = trivia(bytes, cursor + 1);
    }
    cursor = skip_refs(bytes, cursor);
    let (rhs, next) = read_path(bytes, cursor)?;
    found.values.push(ValueBind {
        k,
        name,
        rhs,
        export,
        call: function,
    });
    Some(next)
}

fn take_use(bytes: &[u8], index: usize, k: usize, depth: i32, found: &mut Found) -> Option<usize> {
    let export = exported(bytes, index, depth);
    let mut cursor = trivia(bytes, index + 3);
    parse_tree(bytes, &mut cursor, &[], export, k, found).then_some(skip_semi(bytes, cursor))
}

fn parse_tree(
    bytes: &[u8],
    cursor: &mut usize,
    prefix: &[Vec<u8>],
    export: bool,
    k: usize,
    found: &mut Found,
) -> bool {
    *cursor = trivia(bytes, *cursor);
    if bytes.get(*cursor) == Some(&b'{') {
        *cursor += 1;
        loop {
            *cursor = trivia(bytes, *cursor);
            if bytes.get(*cursor) == Some(&b'}') {
                *cursor += 1;
                return true;
            }
            if !parse_tree(bytes, cursor, prefix, export, k, found) {
                return false;
            }
            *cursor = trivia(bytes, *cursor);
            if bytes.get(*cursor) == Some(&b',') {
                *cursor += 1;
                continue;
            }
            if bytes.get(*cursor) == Some(&b'}') {
                *cursor += 1;
                return true;
            }
            return false;
        }
    }
    if bytes.get(*cursor) == Some(&b'*') {
        *cursor += 1;
        return true;
    }
    let mut segs = prefix.to_vec();
    loop {
        *cursor = trivia(bytes, *cursor);
        if word(bytes, *cursor, b"self") {
            segs.push(b"self".to_vec());
            *cursor += 4;
        } else if let Some((name, next)) = raw_ident(bytes, *cursor) {
            segs.push(name.to_vec());
            *cursor = next;
        } else {
            return false;
        }
        *cursor = trivia(bytes, *cursor);
        if bytes
            .get(*cursor..)
            .is_some_and(|rest| rest.starts_with(b"::"))
        {
            let next = trivia(bytes, *cursor + 2);
            if bytes.get(next) == Some(&b'{')
                || bytes.get(next) == Some(&b'*')
                || word(bytes, next, b"self")
                || raw_ident(bytes, next).is_some()
            {
                *cursor = next;
                if bytes.get(*cursor) == Some(&b'{') || bytes.get(*cursor) == Some(&b'*') {
                    return parse_tree(bytes, cursor, &segs, export, k, found);
                }
                continue;
            }
        }
        break;
    }
    let Some(mut bind) = segs.last().cloned() else {
        return false;
    };
    *cursor = trivia(bytes, *cursor);
    if word(bytes, *cursor, b"as") {
        *cursor = trivia(bytes, *cursor + 2);
        let Some((name, next)) = raw_ident(bytes, *cursor) else {
            return false;
        };
        bind = name.to_vec();
        *cursor = next;
    }
    if bind != b"self" {
        found.uses.push(UseBind {
            k,
            name: bind,
            path: segs,
            export,
        });
    }
    true
}

fn take_macro(bytes: &[u8], index: usize, k: usize, found: &mut Found) -> Option<usize> {
    let mut cursor = trivia(bytes, index + b"macro_rules".len());
    if bytes.get(cursor) != Some(&b'!') {
        return None;
    }
    cursor = trivia(bytes, cursor + 1);
    let (name, next) = raw_ident(bytes, cursor)?;
    let name = name.to_vec();
    cursor = trivia(bytes, next);
    let (inner, end) = group_span(bytes, cursor)?;
    if let Some((rhs, export)) = macro_alias(&bytes[inner..end - 1]) {
        found.macros.push(MacBind {
            k,
            name,
            rhs,
            export,
        });
    }
    Some(end)
}

fn group_span(bytes: &[u8], index: usize) -> Option<(usize, usize)> {
    let end = skip_delim(bytes, index)?;
    Some((index + 1, end))
}

fn macro_alias(body: &[u8]) -> Option<(Vec<Vec<u8>>, bool)> {
    let mut index = 0;
    while index < body.len() {
        if let Some(next) = noise(body, index) {
            index = next;
            continue;
        }
        if word(body, index, b"type") {
            let mut cursor = trivia(body, index + 4);
            if body.get(cursor) == Some(&b'$') {
                cursor = trivia(body, cursor + 1);
                if let Some((_, next)) = raw_ident(body, cursor) {
                    cursor = trivia(body, next);
                    if body.get(cursor) == Some(&b'=')
                        && let Some((rhs, _)) = read_path(body, trivia(body, cursor + 1))
                    {
                        return Some((rhs, is_pub(body, index)));
                    }
                }
            }
        }
        index += 1;
    }
    None
}

fn take_invoke(
    bytes: &[u8],
    index: usize,
    k: usize,
    depth: i32,
    found: &mut Found,
) -> Option<usize> {
    if !boundary_before(bytes, index) {
        return None;
    }
    let (path, mut cursor) = read_path(bytes, index)?;
    cursor = trivia(bytes, cursor);
    if bytes.get(cursor) != Some(&b'!') {
        return None;
    }
    cursor = trivia(bytes, cursor + 1);
    if bytes.get(cursor) != Some(&b'(') {
        return None;
    }
    cursor = trivia(bytes, cursor + 1);
    let (arg, next) = raw_ident(bytes, cursor)?;
    let arg = arg.to_vec();
    cursor = trivia(bytes, next);
    if bytes.get(cursor) != Some(&b')') {
        return None;
    }
    found.invokes.push(Invoke {
        k,
        path,
        arg,
        root: depth == 0,
    });
    Some(cursor + 1)
}
