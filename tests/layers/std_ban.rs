use super::{clean, hit, scan};

const PLACE: &str = "crates/yomi-core/src/lib.rs";

#[test]
fn raw_colon_and_self_std_aliases_fail() {
    let probes = [
        "use r#std as s;\ns::r#env::var(\"x\");\n",
        "use ::std as s;\ns::fs::read(\"x\");\n",
        "pub use ::std as s;\ns::fs::read(\"x\");\n",
        "extern crate r#std as s;\ns::fs::read(\"x\");\n",
        "extern crate r#std as s;\nuse s::{env};\n",
        "use std::{self as s};\ns::fs::read(\"x\");\n",
        "use std::{self as s};\nuse s::{env};\n",
        "use std::{self as r#s};\nr#s::env::var(\"x\");\n",
        "use ::std::{self as s};\ns::fs::read(\"x\");\n",
    ];
    for probe in probes {
        let hits = scan::source_hits("yomi-core", PLACE, probe);
        assert!(
            hits.iter()
                .any(|item| item.contains("std::fs") || item.contains("std::env")),
            "{probe:?} -> {hits:?}"
        );
    }
    hit(
        &scan::source_hits(
            "yomi-core",
            "crates/yomi-core/tests/probe.rs",
            "use ::std as s;\ns::fs::read(\"x\");\n",
        ),
        "std::fs",
    );
}

#[test]
fn std_globs_fail_in_l0_l3() {
    let probes = [
        "use std::*;\nfn f() { let _ = fs::read(\"x\"); }\n",
        "use std::*;\nfn f() { let _ = env::var(\"x\"); }\n",
        "use std::{*};\nfn f() { let _ = fs::read(\"x\"); }\n",
        "use ::std::*;\nfn f() { let _ = fs::read(\"x\"); }\n",
        "use r#std::{*};\nfn f() { let _ = env::var(\"x\"); }\n",
        "pub use ::std::*;\nfn f() { let _ = fs::read(\"x\"); }\n",
        "use std as s;\nuse s::*;\nfn f() { let _ = fs::read(\"x\"); }\n",
        "use std as s;\nuse s::{*};\nfn f() { let _ = env::var(\"x\"); }\n",
        "extern crate std as s;\nuse s::*;\nfn f() { let _ = fs::read(\"x\"); }\n",
    ];
    for probe in probes {
        hit(&scan::source_hits("yomi-core", PLACE, probe), "std::*");
    }
}

#[test]
fn chained_std_aliases_fail() {
    let probes = [
        "use std as s;\nuse s as t;\nt::fs::read(\"x\");\n",
        "use ::std as s;\nuse s as t;\nt::env::var(\"X\");\n",
        "extern crate std as s;\nuse s as t;\nt::fs::read(\"x\");\n",
        "use std::{self as s};\nuse s as t;\nt::fs::read(\"x\");\n",
        "use std as s;\nuse s::{self as t};\nt::fs::read(\"x\");\n",
        "use std as s;\nuse s::{self as t};\nuse t::*;\nfn f() { let _ = fs::read(\"x\"); }\n",
        "use std as a;\nuse a as b;\nuse b as c;\nc::fs::read(\"x\");\n",
        "use std as r#s;\nuse r#s as t;\nt::fs::read(\"x\");\n",
        "use std as s;\nuse s::self as t;\nt::fs::read(\"x\");\n",
        "pub(crate) use std as s;\npub(crate) use s as t;\nt::env::var(\"X\");\n",
    ];
    for probe in probes {
        let hits = scan::source_hits("yomi-core", PLACE, probe);
        assert!(
            hits.iter().any(|item| item.contains("std::fs")
                || item.contains("std::env")
                || item.contains("std::*")),
            "{probe:?} -> {hits:?}"
        );
    }
}

#[test]
fn nested_fs_and_narrow_globs_pass() {
    clean(&scan::source_hits(
        "yomi-core",
        PLACE,
        "use std::{os::unix::fs};\nuse std::os::unix::fs::MetadataExt;\nuse std::io::*;\nuse std::{io::*};\nuse std as s;\nuse s::io::*;\nuse std::{self as s};\ns::io::Read;\nfn f() { let _ = std::fspath::A; }\nextern crate std;\n",
    ));
    clean(&scan::source_hits(
        "yomi-web",
        "crates/yomi-web/src/lib.rs",
        "use std::*;\nfn f() { let _ = fs::read(\"x\"); }\nuse ::std as s;\ns::env::var(\"x\");\n",
    ));
    clean(&scan::source_hits(
        "yomi-core",
        PLACE,
        "// use ::std as s;\n// use std::*;\n// use r#std as s;\nfn f() { let _ = s::fs::read(\"x\"); }\n",
    ));
    clean(&scan::source_hits(
        "yomi-core",
        PLACE,
        "use std as s;\nuse s as t;\nfn f() { let _ = t::io::Read; }\nuse s::io as u;\nfn g() { let _ = u::Read; }\nuse my_mod::std as v;\nfn h() { let _ = v::fs::read(\"x\"); }\n",
    ));
}

#[test]
fn std_free_functions_in_l1_fail() {
    let place = "crates/yomi-core/src/lib.rs";
    hit(
        &scan::source_hits(
            "yomi-core",
            place,
            "pub fn f() { let _ = std::fs::read(\"x\"); }\n",
        ),
        "std::fs",
    );
    hit(
        &scan::source_hits(
            "yomi-core",
            place,
            "pub fn f() { let _ = std::env::vars(); }\n",
        ),
        "std::env",
    );
    hit(
        &scan::source_hits(
            "yomi-core",
            place,
            "pub fn f() { let _ = std::\n    fs::read(\"x\"); }\n",
        ),
        "std::fs",
    );
    hit(
        &scan::source_hits(
            "yomi-core",
            place,
            "pub fn f() { let _ = std :: env :: vars(); }\n",
        ),
        "std::env",
    );
}

#[test]
fn std_paths_outside_l0_l3_or_in_noise_pass() {
    let src = "pub fn f() { let _ = std::fs::read(\"x\"); }\n";
    clean(&scan::source_hits(
        "yomi-web",
        "crates/yomi-web/src/lib.rs",
        src,
    ));
    clean(&scan::source_hits(
        "yomi-gates",
        "tests/layers/main.rs",
        src,
    ));
    clean(&scan::source_hits(
        "yomi-core",
        "crates/yomi-core/src/lib.rs",
        "// std::fs::read\n/* std::env::vars */\nlet _ = \"std::fs::read\";\nfn f() { let _ = std::fspath::A; }\n",
    ));
}

#[test]
fn grouped_aliased_and_raw_std_paths_fail() {
    let place = "crates/yomi-core/src/lib.rs";
    let probes = [
        "use std::{fs::read};\n",
        "use std::{\n    fs::read,\n};\n",
        "use std::{env::var};\n",
        "use std::{env, fs};\n",
        "use std as s;\ns::fs::read(\"x\");\n",
        "use std as s;\ns::{fs::read};\n",
        "extern crate std as s;\ns::env::vars();\n",
        "use std as r#s;\nr#s::fs::read(\"x\");\n",
        "pub fn f() { let _ = std::r#fs::read(\"x\"); }\n",
        "pub fn f() { let _ = std::r#env::vars(); }\n",
    ];
    for probe in probes {
        let hits = scan::source_hits("yomi-core", place, probe);
        assert!(
            hits.iter()
                .any(|item| item.contains("std::fs") || item.contains("std::env")),
            "{probe:?} -> {hits:?}"
        );
    }
    let both = scan::source_hits("yomi-core", place, "use std::{env, fs};\n");
    hit(&both, "std::env");
    hit(&both, "std::fs");
    clean(&scan::source_hits(
        "yomi-web",
        "crates/yomi-web/src/lib.rs",
        "use std::{fs::read};\nuse std as s;\ns::env::vars();\n",
    ));
    clean(&scan::source_hits(
        "yomi-gates",
        "tests/layers/main.rs",
        "use std::{fs::read};\n",
    ));
    clean(&scan::source_hits(
        "yomi-core",
        place,
        "// use std::{fs::read}\n// use std as s;\nlet _ = \"use std::{env::var}\";\nfn f() { let _ = s::fs::read(\"x\"); }\nuse std::{io::Read};\nfn g() { let _ = std::fspath::A; }\n",
    ));
    clean(&scan::source_hits(
        "yomi-core",
        place,
        "use std as s;\ns::io::Read;\n",
    ));
}

#[test]
fn qualified_std_alias_renames_fail() {
    let probes = [
        "use std as s;\nuse super::s as t;\nt::fs::read(\"x\");\n",
        "use std as s;\nuse crate::s as t;\nt::env::var(\"X\");\n",
        "use std as s;\nuse super::super::s as t;\nt::fs::read(\"x\");\n",
        "use std as s;\npub(crate) use super::s as t;\nt::fs::read(\"x\");\n",
        "use std as s;\nuse self::s as t;\nt::env::var(\"X\");\n",
        "use std as s;\nuse super::{s as t};\nt::fs::read(\"x\");\n",
        "use std as s;\nuse crate::{s as t};\nt::env::var(\"X\");\n",
        "use ::std as s;\nuse super::s as t;\nuse t as u;\nu::fs::read(\"x\");\n",
    ];
    for probe in probes {
        let hits = scan::source_hits("yomi-core", PLACE, probe);
        assert!(
            hits.iter()
                .any(|item| item.contains("std::fs") || item.contains("std::env")),
            "{probe:?} -> {hits:?}"
        );
    }
    clean(&scan::source_hits(
        "yomi-core",
        PLACE,
        "use std as s;\nuse other::s as t;\nfn f() { let _ = t::fs::read(\"x\"); }\n",
    ));
    clean(&scan::source_hits(
        "yomi-core",
        PLACE,
        "use my_mod::std as v;\nfn h() { let _ = v::fs::read(\"x\"); }\n",
    ));
    clean(&scan::source_hits(
        "yomi-core",
        PLACE,
        "use crate::std as t;\nfn f() { let _ = t::fs::read(\"x\"); }\n",
    ));
    clean(&scan::source_hits(
        "yomi-core",
        PLACE,
        "mod inner { pub(crate) use std as s; }\nuse crate::inner::other as t;\nfn f() { let _ = t::fs::read(\"x\"); }\n",
    ));
}

#[test]
fn module_path_reexport_fails() {
    let probes = [
        "mod inner { pub(crate) use std as s; }\nuse crate::inner::s as t;\nt::fs::read(\"x\");\n",
        "mod inner { pub(crate) use std as s; }\nuse crate::inner::s as t;\nt::env::vars();\n",
        "mod inner { pub(crate) use std as s; }\nuse crate::inner::{s as t};\nt::env::var(\"X\");\n",
        "mod inner { pub(crate) use std as s; }\nuse super::inner::s as t;\nt::fs::read(\"x\");\n",
        "mod inner { pub(crate) use std as s; }\nuse crate::r#inner::s as t;\nt::env::vars();\n",
    ];
    for probe in probes {
        let hits = scan::source_hits("yomi-core", PLACE, probe);
        assert!(
            hits.iter()
                .any(|item| item.contains("std::fs") || item.contains("std::env")),
            "{probe:?} -> {hits:?}"
        );
    }
}

#[test]
fn macro_rules_std_paste_fails() {
    let probes = [
        "macro_rules! m { ($p:ident) => { $p::fs::read(\"x\") }; }\nm!(std);\n",
        "macro_rules! m { ($p:ident) => { $p::env::var(\"X\") }; }\nm!(::std);\n",
        "macro_rules! m { ($p:ident) => { $p::fs::metadata(\"x\") }; }\nm!(r#std);\n",
        "macro_rules! m { ($p:ident) => { $p::fs::read(\"x\") }; }\nm!{std}\n",
        "macro_rules! m { ($p:ident) => { $p::fs::read(\"x\") }; }\nm![std]\n",
        "macro_rules! m { ($p:ident) => { $p::env::vars() }; }\nm!{std}\n",
        "macro_rules! m { ($p:ident) => { $p::env::home_dir() }; }\nm!{std}\n",
        "macro_rules! m { ($p:ident) => { $p::env::home_dir() }; }\nm![std]\n",
        "macro_rules! m { ($p:ident) => { $p::env::home_dir() }; }\nm! { std }\n",
        "macro_rules! m { ($m:ident) => { std::$m::read(\"x\") }; }\n",
        "macro_rules! m { ($m:ident) => { ::std::$m }; }\n",
    ];
    for probe in probes {
        let hits = scan::source_hits("yomi-core", PLACE, probe);
        assert!(
            hits.iter().any(|item| {
                item.contains("std::fs") || item.contains("std::env") || item.contains("std::$")
            }),
            "{probe:?} -> {hits:?}"
        );
    }
    clean(&scan::source_hits(
        "yomi-core",
        PLACE,
        "macro_rules! m { ($p:ident) => { $p::io::Read }; }\nmacro_rules! n { ($m:ident) => { other::$m }; }\n",
    ));
    clean(&scan::source_hits(
        "yomi-core",
        PLACE,
        "macro_rules! m { ($p:ident) => { $p::fs::metadata(\"x\") }; }\nm!(other);\n",
    ));
    clean(&scan::source_hits(
        "yomi-core",
        PLACE,
        "macro_rules! m { ($p:ident) => { $p::fs::metadata(\"x\") }; }\nm!{other}\n",
    ));
    clean(&scan::source_hits(
        "yomi-core",
        PLACE,
        "macro_rules! m { ($p:ident) => { $p::env::home_dir() }; }\nm![other]\n",
    ));
    let ignored = [
        "macro_rules! m { ($p:ident) => { $p::fs::metadata(\"x\") }; }\nstringify!(std);\n",
        "macro_rules! m { ($p:ident) => { $p::fs::metadata(\"x\") }; }\nconcat!(std);\n",
        "macro_rules! m { ($p:ident) => { $p::fs::metadata(\"x\") }; }\nvec![std];\n",
    ];
    for probe in ignored {
        clean(&scan::source_hits("yomi-core", PLACE, probe));
    }
}

#[test]
fn cross_file_std_reexport_fails() {
    let files = [
        (
            "crates/yomi-core/src/inner.rs",
            "pub(crate) use std as s;\n",
        ),
        (
            "crates/yomi-core/src/lib.rs",
            "mod inner;\nuse crate::inner::s as t;\nt::env::vars();\n",
        ),
    ];
    let hits = scan::crate_source_hits("yomi-core", &files);
    assert!(
        hits.iter().any(|item| item.contains("std::env")),
        "{hits:?}"
    );
    let macro_files = [
        (
            "crates/yomi-core/src/mac.rs",
            "macro_rules! m { ($p:ident) => { $p::env::home_dir() }; }\n",
        ),
        (
            "crates/yomi-core/src/lib.rs",
            "#[macro_use]\nmod mac;\nm!{std}\n",
        ),
    ];
    let hits = scan::crate_source_hits("yomi-core", &macro_files);
    assert!(
        hits.iter().any(|item| item.contains("std::env")),
        "{hits:?}"
    );
    let bracket = [
        (
            "crates/yomi-core/src/mac.rs",
            "macro_rules! m { ($p:ident) => { $p::env::vars() }; }\n",
        ),
        (
            "crates/yomi-core/src/lib.rs",
            "#[macro_use]\nmod mac;\nm![std]\n",
        ),
    ];
    let hits = scan::crate_source_hits("yomi-core", &bracket);
    assert!(
        hits.iter().any(|item| item.contains("std::env")),
        "{hits:?}"
    );
    clean(&scan::crate_source_hits(
        "yomi-core",
        &[
            ("crates/yomi-core/src/inner.rs", "pub struct s;\n"),
            (
                "crates/yomi-core/src/lib.rs",
                "mod inner;\nuse crate::inner::s as t;\nfn f() { let _ = t::fs::read(\"x\"); }\n",
            ),
        ],
    ));
    clean(&scan::crate_source_hits(
        "yomi-core",
        &[
            (
                "crates/yomi-core/src/mac.rs",
                "macro_rules! m { ($p:ident) => { $p::fs::metadata(\"x\") }; }\n",
            ),
            (
                "crates/yomi-core/src/lib.rs",
                "#[macro_use]\nmod mac;\nm!(other);\n",
            ),
        ],
    ));
    clean(&scan::crate_source_hits(
        "yomi-core",
        &[
            (
                "crates/yomi-core/src/inner.rs",
                "pub(crate) use std as s;\n",
            ),
            (
                "crates/yomi-core/src/other.rs",
                "pub mod s { pub fn fs() {} }\npub fn f() { s::fs(); }\n",
            ),
        ],
    ));
    let hits = scan::crate_source_hits(
        "yomi-core",
        &[
            (
                "crates/yomi-core/src/inner.rs",
                "pub(crate) use std as s;\ns::fs::read(\"x\");\n",
            ),
            ("crates/yomi-core/src/other.rs", "pub fn f() {}\n"),
        ],
    );
    assert!(hits.iter().any(|item| item.contains("std::fs")), "{hits:?}");
    clean(&scan::crate_source_hits(
        "yomi-core",
        &[
            (
                "crates/yomi-core/src/mac.rs",
                "macro_rules! m { ($p:ident) => { $p::env::home_dir() }; }\n",
            ),
            (
                "crates/yomi-core/src/lib.rs",
                "#[macro_use]\nmod mac;\nstringify!(std);\nconcat!(std);\nvec![std];\n",
            ),
        ],
    ));
    let unrenamed = [
        "mod inner;\nuse crate::inner::s;\ns::env::vars();\n",
        "mod inner;\nuse crate::inner::s;\ns::env::home_dir();\n",
        "mod inner;\nfn f() { crate::inner::s::env::vars(); }\n",
        "mod inner;\nfn f() { crate::inner::s::env::home_dir(); }\n",
        "mod inner;\nfn f() { crate::inner::s::fs::read(\"x\"); }\n",
    ];
    for lib in unrenamed {
        let hits = scan::crate_source_hits(
            "yomi-core",
            &[
                (
                    "crates/yomi-core/src/inner.rs",
                    "pub(crate) use std as s;\n",
                ),
                ("crates/yomi-core/src/lib.rs", lib),
            ],
        );
        assert!(
            hits.iter()
                .any(|item| item.contains("std::fs") || item.contains("std::env")),
            "{lib:?} -> {hits:?}"
        );
    }
    let hits = scan::source_hits(
        "yomi-core",
        PLACE,
        "mod inner { pub(crate) use std as s; }\nuse crate::inner::s;\ns::env::vars();\n",
    );
    assert!(
        hits.iter().any(|item| item.contains("std::env")),
        "{hits:?}"
    );
    clean(&scan::crate_source_hits(
        "yomi-core",
        &[
            (
                "crates/yomi-core/src/inner.rs",
                "pub(crate) use std as s;\n",
            ),
            (
                "crates/yomi-core/src/lib.rs",
                "fn f() { crate::other::s::fs::read(\"x\"); }\n",
            ),
        ],
    ));
}
