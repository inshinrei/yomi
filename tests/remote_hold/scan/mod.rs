mod lex;
mod manifest;
mod mint;
mod parse;
mod walk;

pub(crate) use manifest::harness_hits;

use lex::{boundary_after, boundary_before};
use std::collections::BTreeMap;

const TYPE_BAN: &[&str] = &[
    "crates/yomi-apple/",
    "crates/yomi-auth/",
    "crates/yomi-config/",
    "crates/yomi-core/",
    "crates/yomi-outbox/",
    "crates/yomi-prim/",
    "crates/yomi-query/",
    "crates/yomi-sim/",
    "crates/yomi-storage/",
    "crates/yomi-web/",
];

/// Outbox encode/bind glue holds the cap. `RemoteId` stays banned there.
const CAP_BAN: &[&str] = &[
    "crates/yomi-apple/",
    "crates/yomi-auth/",
    "crates/yomi-config/",
    "crates/yomi-core/",
    "crates/yomi-prim/",
    "crates/yomi-query/",
    "crates/yomi-sim/",
    "crates/yomi-storage/",
    "crates/yomi-web/",
];

const MINT_ALLOW: &[&str] = &["crates/yomi-bench/", "crates/yomi-id/", "crates/yomi-net/"];

struct Bag {
    rust_name: String,
    types: Vec<Vec<u8>>,
    type_pub: Vec<Vec<u8>>,
    values: Vec<Val>,
    value_pub: Vec<Val>,
    macros: Vec<Mac>,
}

struct Val {
    name: Vec<u8>,
    call: bool,
}

struct Mac {
    name: Vec<u8>,
    rhs: Vec<Vec<u8>>,
    export: bool,
}

pub(super) struct TypeBind {
    pub(super) k: usize,
    pub(super) name: Vec<u8>,
    pub(super) rhs: Vec<Vec<u8>>,
    pub(super) export: bool,
}

pub(super) struct ValueBind {
    pub(super) k: usize,
    pub(super) name: Vec<u8>,
    pub(super) rhs: Vec<Vec<u8>>,
    pub(super) export: bool,
    pub(super) call: bool,
}

pub(super) struct UseBind {
    pub(super) k: usize,
    pub(super) name: Vec<u8>,
    pub(super) path: Vec<Vec<u8>>,
    pub(super) export: bool,
}

pub(super) struct MacBind {
    pub(super) k: usize,
    pub(super) name: Vec<u8>,
    pub(super) rhs: Vec<Vec<u8>>,
    pub(super) export: bool,
}

pub(super) struct Invoke {
    pub(super) k: usize,
    pub(super) path: Vec<Vec<u8>>,
    pub(super) arg: Vec<u8>,
    pub(super) root: bool,
}

#[derive(Default)]
pub(super) struct Found {
    pub(super) types: Vec<TypeBind>,
    pub(super) values: Vec<ValueBind>,
    pub(super) uses: Vec<UseBind>,
    pub(super) macros: Vec<MacBind>,
    pub(super) invokes: Vec<Invoke>,
}

pub(crate) fn mentions(bytes: &[u8], name: &[u8]) -> bool {
    bytes
        .windows(name.len())
        .enumerate()
        .any(|(index, window)| {
            window == name
                && boundary_before(bytes, index)
                && boundary_after(bytes, index + name.len())
        })
}

pub(crate) fn type_mention(path: &str, bytes: &[u8]) -> Option<&'static str> {
    if !TYPE_BAN.iter().any(|prefix| path.starts_with(prefix)) {
        return None;
    }
    if mentions(bytes, b"RemoteId") {
        return Some("RemoteId");
    }
    if CAP_BAN.iter().any(|prefix| path.starts_with(prefix)) && mentions(bytes, b"CodecCap") {
        return Some("CodecCap");
    }
    None
}

pub(crate) fn mints(bytes: &[u8]) -> bool {
    hits(&[("crates/yomi-core/src/lib.rs", bytes)])
        .iter()
        .any(|hit| hit.ends_with("CodecCap::new"))
}

pub(crate) fn hits(files: &[(&str, &[u8])]) -> Vec<String> {
    let mut order = Vec::new();
    let mut grouped: BTreeMap<String, Vec<(&str, &[u8])>> = BTreeMap::new();
    for (rel, bytes) in files {
        if !rust_source(rel) {
            continue;
        }
        let Some(prefix) = crate_prefix(rel) else {
            continue;
        };
        if !order.iter().any(|item: &String| item == &prefix) {
            order.push(prefix.clone());
        }
        grouped.entry(prefix).or_default().push((*rel, *bytes));
    }
    if !order.iter().any(|item| item == "crates/yomi-id/") {
        order.push("crates/yomi-id/".to_string());
    }
    let mut bags: Vec<Bag> = order.iter().map(|prefix| Bag::new(prefix)).collect();
    let mut found = Found::default();
    for (index, prefix) in order.iter().enumerate() {
        if let Some(group) = grouped.get(prefix) {
            for (_, bytes) in group {
                parse::harvest(bytes, index, &mut found);
            }
        }
    }
    for bag in &mut bags {
        push_name(&mut bag.types, b"CodecCap");
    }
    if let Some(id) = bags.iter_mut().find(|bag| bag.rust_name == "yomi_id") {
        push_name(&mut id.type_pub, b"CodecCap");
    }
    resolve(&mut bags, &found);
    let mut hits = Vec::new();
    for (prefix, group) in &grouped {
        let Some(index) = order.iter().position(|item| item == prefix) else {
            continue;
        };
        let allow = MINT_ALLOW.iter().any(|item| prefix == *item);
        let ban = TYPE_BAN.iter().any(|item| prefix == *item);
        let cap_ban = CAP_BAN.iter().any(|item| prefix == *item);
        for (rel, bytes) in group {
            if ban && mentions(bytes, b"RemoteId") {
                hits.push(format!("{rel}: RemoteId"));
            }
            if cap_ban && mentions(bytes, b"CodecCap") {
                hits.push(format!("{rel}: CodecCap"));
            }
            if !allow && mint::file_mints(bytes, &bags, index) {
                hits.push(format!("{rel}: CodecCap::new"));
            }
        }
    }
    hits.sort();
    hits.dedup();
    hits
}

fn rust_source(path: &str) -> bool {
    path.starts_with("crates/")
        && path.rsplit_once('.').is_some_and(|(stem, ext)| {
            !stem.is_empty() && !ext.contains('/') && ext.eq_ignore_ascii_case("rs")
        })
}

fn crate_prefix(path: &str) -> Option<String> {
    let rest = path.strip_prefix("crates/")?;
    let name = rest.split('/').next()?;
    if name.is_empty() {
        None
    } else {
        Some(format!("crates/{name}/"))
    }
}

impl Bag {
    fn new(prefix: &str) -> Self {
        let rust_name = prefix
            .trim_start_matches("crates/")
            .trim_end_matches('/')
            .replace('-', "_");
        Self {
            rust_name,
            types: Vec::new(),
            type_pub: Vec::new(),
            values: Vec::new(),
            value_pub: Vec::new(),
            macros: Vec::new(),
        }
    }
}

fn push_name(names: &mut Vec<Vec<u8>>, name: &[u8]) {
    if !names.iter().any(|item| item == name) {
        names.push(name.to_vec());
    }
}

fn resolve(bags: &mut [Bag], found: &Found) {
    for mac in &found.macros {
        bags[mac.k].macros.push(Mac {
            name: mac.name.clone(),
            rhs: mac.rhs.clone(),
            export: mac.export,
        });
    }
    loop {
        let mut grew = false;
        for bind in &found.types {
            if is_type(bags, bind.k, &bind.rhs) {
                grew |= add_type(&mut bags[bind.k], &bind.name, bind.export);
            }
        }
        for invoke in &found.invokes {
            let Some((rhs, export)) =
                find_mac(bags, invoke.k, &invoke.path).map(|mac| (mac.rhs.clone(), mac.export))
            else {
                continue;
            };
            if is_type(bags, invoke.k, &rhs) {
                grew |= add_type(&mut bags[invoke.k], &invoke.arg, export && invoke.root);
            }
        }
        for bind in &found.uses {
            if is_type(bags, bind.k, &bind.path) {
                grew |= add_type(&mut bags[bind.k], &bind.name, bind.export);
            }
        }
        if !grew {
            break;
        }
    }
    for bind in &found.values {
        if is_type(bags, bind.k, &bind.rhs) {
            add_value(&mut bags[bind.k], &bind.name, bind.call, bind.export);
        }
    }
    loop {
        let mut grew = false;
        for bind in &found.uses {
            if let Some(call) = use_value(bags, bind) {
                grew |= add_value(&mut bags[bind.k], &bind.name, call, bind.export);
            }
        }
        if !grew {
            break;
        }
    }
}

fn is_rel(seg: &[u8]) -> bool {
    seg == b"crate" || seg == b"self" || seg == b"super"
}

fn bag_named<'a>(bags: &'a [Bag], name: &[u8]) -> Option<&'a Bag> {
    bags.iter().find(|bag| bag.rust_name.as_bytes() == name)
}

fn has(names: &[Vec<u8>], name: &[u8]) -> bool {
    names.iter().any(|item| item == name)
}

fn is_type(bags: &[Bag], k: usize, path: &[Vec<u8>]) -> bool {
    match path {
        [] => false,
        [one] => one.as_slice() == b"CodecCap" || has(&bags[k].types, one),
        [head, rest @ ..] if is_rel(head) => is_type(bags, k, rest),
        [head, name] => bag_named(bags, head).is_some_and(|bag| has(&bag.type_pub, name)),
        _ => false,
    }
}

fn add_type(bag: &mut Bag, name: &[u8], export: bool) -> bool {
    if is_rel(name) {
        return false;
    }
    let mut grew = false;
    if !has(&bag.types, name) {
        bag.types.push(name.to_vec());
        grew = true;
    }
    if export && !has(&bag.type_pub, name) {
        bag.type_pub.push(name.to_vec());
        grew = true;
    }
    grew
}

fn add_value(bag: &mut Bag, name: &[u8], call: bool, export: bool) -> bool {
    let mut grew = false;
    if !bag
        .values
        .iter()
        .any(|item| item.name == name && item.call == call)
    {
        bag.values.push(Val {
            name: name.to_vec(),
            call,
        });
        grew = true;
    }
    if export
        && !bag
            .value_pub
            .iter()
            .any(|item| item.name == name && item.call == call)
    {
        bag.value_pub.push(Val {
            name: name.to_vec(),
            call,
        });
        grew = true;
    }
    grew
}

fn find_mac<'a>(bags: &'a [Bag], k: usize, path: &[Vec<u8>]) -> Option<&'a Mac> {
    match path {
        [name] => bags[k].macros.iter().find(|mac| &mac.name == name),
        [head, name] if is_rel(head) => bags[k].macros.iter().find(|mac| &mac.name == name),
        [head, name] => {
            bag_named(bags, head).and_then(|bag| bag.macros.iter().find(|mac| &mac.name == name))
        }
        _ => None,
    }
}

fn use_value(bags: &[Bag], bind: &UseBind) -> Option<bool> {
    if let Some((last, head)) = bind.path.split_last()
        && (last.as_slice() == b"new" || last.as_slice() == b"default")
        && !head.is_empty()
        && is_type(bags, bind.k, head)
    {
        return Some(true);
    }
    lookup_call(bags, bind.k, &bind.path)
}

fn lookup_call(bags: &[Bag], k: usize, path: &[Vec<u8>]) -> Option<bool> {
    match path {
        [name] => bags[k]
            .values
            .iter()
            .find(|item| &item.name == name)
            .map(|item| item.call),
        [head, rest @ ..] if is_rel(head) => lookup_call(bags, k, rest),
        [head, name] => bag_named(bags, head).and_then(|bag| {
            bag.value_pub
                .iter()
                .find(|item| &item.name == name)
                .map(|item| item.call)
        }),
        _ => None,
    }
}
