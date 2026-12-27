//! `race-harness` on package `yomi-id` is legal only in a dev-dependency table.

use std::collections::BTreeMap;

use super::walk::{
    array_tokens, balanced, field_rest, is_header, quoted_strings, scalar, segments, split_eq,
    strip_comment, unquote,
};

const PACKAGE: &str = "yomi-id";
const FEATURE: &str = "race-harness";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Dev,
    Dep,
    Catalog,
}

enum Section {
    Other,
    Package,
    Features,
    Map(Kind),
    One(Kind),
}

struct Dep {
    alias: String,
    name: String,
    features: Vec<String>,
    workspace: bool,
}

struct Table {
    kind: Kind,
    deps: Vec<Dep>,
}

impl Dep {
    fn new(name: &str) -> Self {
        Self {
            alias: name.to_string(),
            name: name.to_string(),
            features: Vec::new(),
            workspace: false,
        }
    }
}

pub(crate) fn harness_hits(path: &str, manifest: &str) -> Vec<String> {
    let lines: Vec<&str> = manifest.lines().collect();
    let mut tables = Vec::new();
    let mut deps = BTreeMap::new();
    let mut one = None;
    let mut section = Section::Other;
    let mut package = String::new();
    let mut quotes = Vec::new();
    let mut own_default = false;
    let mut index = 0;
    while index < lines.len() {
        let trimmed = strip_comment(lines[index]).trim().to_string();
        if trimmed.is_empty() {
            index += 1;
            continue;
        }
        if is_header(&trimmed) {
            flush(&section, &mut deps, &mut one, &mut tables);
            let opened = open(&trimmed);
            section = opened.0;
            one = opened.1;
            index += 1;
            continue;
        }
        let mut buf = trimmed;
        index += 1;
        while !balanced(&buf) && index < lines.len() {
            buf.push(' ');
            buf.push_str(strip_comment(lines[index]).trim());
            index += 1;
        }
        let Some((key, value)) = split_eq(&buf) else {
            continue;
        };
        match section {
            Section::Package if key == "name" => {
                if let Some(name) = scalar(value) {
                    package = name;
                }
            }
            Section::Features => {
                quotes.extend(quoted_strings(value));
                if key == "default" && array_tokens(value).iter().any(|item| item == FEATURE) {
                    own_default = true;
                }
            }
            Section::Map(_) => record_map(&mut deps, key, value),
            Section::One(_) => {
                if let Some(dep) = &mut one {
                    set_field(dep, key, value);
                }
            }
            Section::Other | Section::Package => {}
        }
    }
    flush(&section, &mut deps, &mut one, &mut tables);
    finish(path, &package, own_default, &quotes, &tables)
}

fn finish(
    path: &str,
    package: &str,
    own_default: bool,
    quotes: &[String],
    tables: &[Table],
) -> Vec<String> {
    let aliases = catalog(tables);
    let mut hits = Vec::new();
    if package == PACKAGE && own_default {
        hits.push(format!("{path}: race-harness on yomi-id"));
    }
    for table in tables {
        if table.kind == Kind::Dev {
            continue;
        }
        for dep in &table.deps {
            if resolved(dep, &aliases) == PACKAGE && dep.features.iter().any(|item| item == FEATURE)
            {
                hits.push(format!("{path}: race-harness on yomi-id"));
            }
        }
    }
    let names = forward_names(tables, &aliases);
    for quote in quotes {
        if names.iter().any(|name| forwarded(quote, name)) {
            hits.push(format!("{path}: {quote}"));
        }
    }
    hits.sort();
    hits.dedup();
    hits
}

fn catalog(tables: &[Table]) -> BTreeMap<String, String> {
    let mut aliases = BTreeMap::new();
    for table in tables {
        if table.kind != Kind::Catalog {
            continue;
        }
        for dep in &table.deps {
            aliases.insert(dep.alias.clone(), dep.name.clone());
        }
    }
    aliases
}

fn forward_names(tables: &[Table], aliases: &BTreeMap<String, String>) -> Vec<String> {
    let mut names = vec![PACKAGE.to_string()];
    for table in tables {
        if table.kind == Kind::Dev {
            continue;
        }
        for dep in &table.deps {
            if resolved(dep, aliases) == PACKAGE {
                names.push(dep.alias.clone());
            }
        }
    }
    names.sort();
    names.dedup();
    names
}

fn forwarded(quote: &str, name: &str) -> bool {
    let Some(rest) = quote.strip_prefix(name) else {
        return false;
    };
    rest == "/race-harness" || rest == "?/race-harness"
}

fn resolved<'a>(dep: &'a Dep, aliases: &'a BTreeMap<String, String>) -> &'a str {
    if dep.workspace
        && dep.name == dep.alias
        && let Some(real) = aliases.get(&dep.alias)
    {
        return real;
    }
    &dep.name
}

fn flush(
    section: &Section,
    deps: &mut BTreeMap<String, Dep>,
    one: &mut Option<Dep>,
    tables: &mut Vec<Table>,
) {
    let kind = match section {
        Section::Map(kind) | Section::One(kind) => *kind,
        Section::Other | Section::Package | Section::Features => {
            deps.clear();
            *one = None;
            return;
        }
    };
    let mut items: Vec<Dep> = std::mem::take(deps).into_values().collect();
    if let Some(dep) = one.take() {
        items.push(dep);
    }
    if !items.is_empty() {
        tables.push(Table { kind, deps: items });
    }
}

fn open(header: &str) -> (Section, Option<Dep>) {
    let inner = header
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim();
    let segs = segments(inner);
    if let Some(at) = segs.iter().position(|seg| {
        matches!(
            seg.as_str(),
            "dependencies" | "dev-dependencies" | "build-dependencies"
        )
    }) {
        let kind = kind_at(&segs, at);
        if let Some(name) = segs.get(at + 1) {
            return (Section::One(kind), Some(Dep::new(name)));
        }
        return (Section::Map(kind), None);
    }
    if segs.first().is_some_and(|seg| seg == "features") {
        return (Section::Features, None);
    }
    if segs.len() == 1 && segs[0] == "package" {
        return (Section::Package, None);
    }
    (Section::Other, None)
}

fn kind_at(segs: &[String], at: usize) -> Kind {
    if segs[at] == "dev-dependencies" {
        Kind::Dev
    } else if segs[at] == "dependencies" && segs.iter().any(|seg| seg == "workspace") {
        Kind::Catalog
    } else {
        Kind::Dep
    }
}

fn record_map(deps: &mut BTreeMap<String, Dep>, key: &str, value: &str) {
    let (base, field) = split_key(key);
    if base.is_empty() {
        return;
    }
    let dep = deps.entry(base.clone()).or_insert_with(|| Dep::new(&base));
    match field {
        Some(field) => set_field(dep, field, value),
        None => apply_inline(dep, value),
    }
}

fn split_key(key: &str) -> (String, Option<&str>) {
    match key.split_once('.') {
        Some((base, field)) => (unquote(base.trim()), Some(field.trim())),
        None => (unquote(key.trim()), None),
    }
}

fn set_field(dep: &mut Dep, field: &str, value: &str) {
    match field {
        "package" => {
            if let Some(name) = scalar(value) {
                dep.name = name;
            }
        }
        "features" => dep.features = array_tokens(value),
        "workspace" => dep.workspace = scalar(value).as_deref() == Some("true"),
        _ => {}
    }
}

fn apply_inline(dep: &mut Dep, value: &str) {
    if let Some(rest) = field_rest(value, "package") {
        set_field(dep, "package", rest);
    }
    if let Some(rest) = field_rest(value, "features") {
        set_field(dep, "features", rest);
    }
    if let Some(rest) = field_rest(value, "workspace") {
        set_field(dep, "workspace", rest);
    }
}

#[test]
fn dev_dependency_may_enable_race_harness() {
    let hits = harness_hits(
        "crates/yomi-sim/Cargo.toml",
        "[dev-dependencies]\nyomi-id = { path = \"../yomi-id\", features = [\"race-harness\"] }\n",
    );
    assert!(hits.is_empty(), "{hits:?}");
}

#[test]
fn defining_the_feature_is_not_an_enable() {
    let hits = harness_hits(
        "crates/yomi-id/Cargo.toml",
        "[package]\nname = \"yomi-id\"\n\n[features]\nrace-harness = []\n",
    );
    assert!(hits.is_empty(), "{hits:?}");
}

#[test]
fn a_normal_dependency_enable_is_a_hit() {
    assert_eq!(
        harness_hits(
            "a/Cargo.toml",
            "[dependencies]\nyomi-id = { features = [\"race-harness\"] }\n"
        ),
        ["a/Cargo.toml: race-harness on yomi-id"]
    );
}

#[test]
fn feature_forwarding_is_a_hit() {
    assert_eq!(
        harness_hits(
            "a/Cargo.toml",
            "[features]\nextra = [\"yomi-id/race-harness\"]\n"
        ),
        ["a/Cargo.toml: yomi-id/race-harness"]
    );
    assert_eq!(
        harness_hits(
            "a/Cargo.toml",
            "[features]\nextra = [\"yomi-id?/race-harness\"]\n"
        ),
        ["a/Cargo.toml: yomi-id?/race-harness"]
    );
}

#[test]
fn race_harness_tables() {
    let cases = [
        (
            "[build-dependencies]\nyomi-id = { features = [\"race-harness\"] }\n",
            true,
        ),
        (
            "[target.'cfg(unix)'.dependencies]\nyomi-id = { features = [\"race-harness\"] }\n",
            true,
        ),
        (
            "[target.'cfg(not(target_arch = \"wasm32\"))'.dependencies]\nyomi-id = { path = \"../yomi-id\" }\n",
            false,
        ),
        (
            "[target.'cfg(unix)'.dev-dependencies]\nyomi-id = { features = [\"race-harness\"] }\n",
            false,
        ),
        (
            "[target.\"cfg(windows)\".build-dependencies]\nyomi-id = { features = [\"race-harness\"] }\n",
            true,
        ),
        (
            "[dependencies]\nids = { package = \"yomi-id\", features = [\"race-harness\"] }\n",
            true,
        ),
        (
            "[dependencies]\nyomi-id = { package = \"other\", features = [\"race-harness\"] }\n",
            false,
        ),
        (
            "[dev-dependencies.yomi-id]\nfeatures = [\"race-harness\"]\n",
            false,
        ),
        (
            "[dependencies.yomi-id]\nfeatures = [\"race-harness\"]\n",
            true,
        ),
        (
            "[dependencies.ids]\npackage = \"yomi-id\"\nfeatures = [\"race-harness\"]\n",
            true,
        ),
        (
            "[dependencies]\n# yomi-id = { features = [\"race-harness\"] }\nyomi-id = { path = \"../yomi-id\" }\n",
            false,
        ),
        (
            "[dependencies]\nyomi-id = { path = \"a#b\", features = [\"std\"] }\n",
            false,
        ),
        (
            "[dependencies]\nyomi-id = { default-features = false, features = [\"std\"] }\n",
            false,
        ),
        (
            "[dependencies]\nyomi-id = { features = [\"race-harness-extra\"] }\n",
            false,
        ),
        (
            "[package]\nname = \"yomi-id\"\n\n[features]\ndefault = [\"race-harness\"]\n",
            true,
        ),
        (
            "[package]\nname = \"yomi-sim\"\n\n[features]\ndefault = [\"race-harness\"]\n",
            false,
        ),
        (
            "[dependencies]\nyomi-id = { features = [\n  \"race-harness\",\n] }\n",
            true,
        ),
        (
            "[workspace.dependencies]\nyomi-id = { path = \"crates/yomi-id\", features = [\"race-harness\"] }\n",
            true,
        ),
        (
            "[workspace.dependencies]\nids = { package = \"yomi-id\", path = \"crates/yomi-id\" }\n\n[dependencies]\nids = { workspace = true, features = [\"race-harness\"] }\n",
            true,
        ),
        (
            "[workspace.dependencies]\nyomi-id = { path = \"crates/yomi-id\" }\n\n[dev-dependencies]\nyomi-id = { workspace = true, features = [\"race-harness\"] }\n",
            false,
        ),
        (
            "[dependencies]\nids = { package = \"yomi-id\" }\n\n[features]\nextra = [\"ids/race-harness\"]\n",
            true,
        ),
        (
            "[dependencies]\nyomi-id = { path = \"../yomi-id\", features = [\"race-harness\"] } # note\n",
            true,
        ),
    ];
    for (manifest, hit) in cases {
        let hits = harness_hits("C.toml", manifest);
        assert_eq!(!hits.is_empty(), hit, "{manifest}\n{hits:?}");
    }
}
