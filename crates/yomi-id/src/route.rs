use crate::remote::RemoteRaw;
use crate::{EntityKind, IdMap, LocalId};

/// Tagged route param: `L` local, `I` i64, `S` parent kind, parent, and id, `T` text.
/// A string with no tag is not a route param.
pub struct RouteParamProjection;

const _: () = {
    assert!(core::mem::size_of::<RouteParamProjection>() == 0);
    assert!(core::mem::align_of::<RouteParamProjection>() == 1);
};

impl RouteParamProjection {
    pub fn to_route_param<T>(
        ids: &IdMap,
        kind: EntityKind,
        local: LocalId<T>,
    ) -> compact_str::CompactString {
        let canonical = ids.canonical_raw(kind.0, local.raw());
        let Some(remote) = ids.remote_at(kind.0, canonical) else {
            return tagged(b'L', &render_u64(canonical));
        };
        match remote {
            RemoteRaw::Int64(value) => tagged(b'I', &render_i64(*value)),
            RemoteRaw::Text(text) => tagged(b'T', text),
            RemoteRaw::ScopedInt64 {
                parent_kind,
                parent_local,
                id,
            } => {
                let parent = ids.canonical_raw(*parent_kind, *parent_local);
                let mut body = render_u64(u64::from(*parent_kind));
                body.push('/');
                push_u64(&mut body, parent);
                body.push('/');
                push_i64(&mut body, *id);
                tagged(b'S', &body)
            }
        }
    }

    pub fn from_route_param<T>(ids: &IdMap, kind: EntityKind, param: &str) -> Option<LocalId<T>> {
        let (tag, rest) = param.split_at_checked(1)?;
        let kind = kind.0;
        match tag.as_bytes()[0] {
            b'L' => {
                let raw = parse_u64(rest)?;
                if raw == 0 || raw >= ids.next_raw() {
                    return None;
                }
                Some(LocalId::from_raw(ids.canonical_raw(kind, raw)))
            }
            b'I' => {
                let value = parse_i64(rest)?;
                let local = ids.local_for(kind, &RemoteRaw::Int64(value))?;
                Some(LocalId::from_raw(local))
            }
            b'S' => {
                let (parent_kind, parent, id) = split_scoped(rest)?;
                let parent = ids.canonical_raw(parent_kind, parent);
                let local = ids.local_for(
                    kind,
                    &RemoteRaw::ScopedInt64 {
                        parent_kind,
                        parent_local: parent,
                        id,
                    },
                )?;
                Some(LocalId::from_raw(local))
            }
            b'T' => {
                let text = compact_str::CompactString::try_new(rest).ok()?;
                let local = ids.local_for(kind, &RemoteRaw::Text(text))?;
                Some(LocalId::from_raw(local))
            }
            _ => None,
        }
    }
}

fn tagged(tag: u8, body: &str) -> compact_str::CompactString {
    let mut out = compact_str::CompactString::default();
    out.push(char::from(tag));
    out.push_str(body);
    out
}

fn split_scoped(param: &str) -> Option<(u16, u64, i64)> {
    let (parent_kind, rest) = param.split_once('/')?;
    let (parent, id) = rest.split_once('/')?;
    if rest.matches('/').count() != 1 {
        return None;
    }
    let parent_kind = u16::try_from(parse_u64(parent_kind)?).ok()?;
    Some((parent_kind, parse_u64(parent)?, parse_i64(id)?))
}

fn parse_u64(text: &str) -> Option<u64> {
    let value = text.parse::<u64>().ok()?;
    if render_u64(value) == text {
        Some(value)
    } else {
        None
    }
}

fn parse_i64(text: &str) -> Option<i64> {
    let value = text.parse::<i64>().ok()?;
    if render_i64(value) == text {
        Some(value)
    } else {
        None
    }
}

fn render_u64(value: u64) -> compact_str::CompactString {
    let mut out = compact_str::CompactString::default();
    push_u64(&mut out, value);
    out
}

fn render_i64(value: i64) -> compact_str::CompactString {
    let mut out = compact_str::CompactString::default();
    push_i64(&mut out, value);
    out
}

fn push_i64(out: &mut compact_str::CompactString, value: i64) {
    if value < 0 {
        out.push('-');
        push_u64(out, value.unsigned_abs());
    } else {
        push_u64(out, value as u64);
    }
}

fn push_u64(out: &mut compact_str::CompactString, mut value: u64) {
    let mut digits = [0u8; 20];
    let mut index = digits.len();
    loop {
        index -= 1;
        digits[index] = b'0' + (value % 10) as u8;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    while index < digits.len() {
        out.push(char::from(digits[index]));
        index += 1;
    }
}
