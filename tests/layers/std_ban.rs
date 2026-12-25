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
}
