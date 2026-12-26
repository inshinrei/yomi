use crate::remote::RemoteRaw;
use crate::{EntityKind, IdMap, LocalId};

pub struct RouteParamProjection;

impl RouteParamProjection {
    pub fn to_route_param<T>(
        ids: &IdMap,
        kind: EntityKind,
        local: LocalId<T>,
    ) -> compact_str::CompactString {
        let canonical = ids.canonical_raw(kind.0, local.raw());
        let Some(remote) = ids.remote_at(kind.0, canonical) else {
            return render_u64(canonical);
        };
        match remote {
            RemoteRaw::Int64(value) => render_i64(*value),
            RemoteRaw::Text(text) => text.clone(),
            RemoteRaw::ScopedInt64 { parent_local, id } => {
                let mut out = render_u64(*parent_local);
                out.push('/');
                push_i64(&mut out, *id);
                out
            }
        }
    }

    pub fn from_route_param<T>(ids: &IdMap, kind: EntityKind, param: &str) -> Option<LocalId<T>> {
        let kind = kind.0;
        if let Some((parent, id)) = split_scoped(param) {
            let probe = RemoteRaw::ScopedInt64 {
                parent_local: parent,
                id,
            };
            if let Some(local) = ids.local_for(kind, &probe) {
                return Some(LocalId::from_raw(local));
            }
        }
        if let Ok(text) = compact_str::CompactString::try_new(param) {
            let probe = RemoteRaw::Text(text);
            if let Some(local) = ids.local_for(kind, &probe) {
                return Some(LocalId::from_raw(local));
            }
        }
        if let Some(value) = parse_i64(param)
            && let Some(local) = ids.local_for(kind, &RemoteRaw::Int64(value))
        {
            return Some(LocalId::from_raw(local));
        }
        if let Some(raw) = parse_u64(param)
            && raw != 0
            && raw < ids.next_raw()
        {
            return Some(LocalId::from_raw(ids.canonical_raw(kind, raw)));
        }
        None
    }
}

fn split_scoped(param: &str) -> Option<(u64, i64)> {
    let (parent, id) = param.split_once('/')?;
    if param.matches('/').count() != 1 {
        return None;
    }
    Some((parse_u64(parent)?, parse_i64(id)?))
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
