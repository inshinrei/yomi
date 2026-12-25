use super::{clean, scan};

const PLACE: &str = "crates/yomi-core/src/lib.rs";

#[test]
fn relative_and_glob_std_exports_fail() {
    let probes = [
        "mod inner { pub(crate) use std as s; }\nfn f() { self::inner::s::fs::read(\"x\"); }\n",
        "mod inner { pub(crate) use std as s; }\nmod child { fn f() { super::inner::s::env::var(\"x\"); } }\n",
        "mod inner { pub(crate) use std as s; }\nuse crate::inner::*;\nfn f() { s::fs::read(\"x\"); }\n",
        "mod inner { pub(crate) use std as s; }\nuse self::inner::*;\nfn f() { s::env::var(\"x\"); }\n",
        "mod inner { pub(crate) use std as s; }\nmod child { use super::inner::*; fn f() { s::fs::read(\"x\"); } }\n",
        "mod inner { pub(crate) use std as s; }\nuse crate::inner::{*};\nfn f() { s::env::vars(); }\n",
    ];
    for probe in probes {
        let hits = scan::source_hits("yomi-core", PLACE, probe);
        assert!(
            hits.iter()
                .any(|item| item.contains("std::fs") || item.contains("std::env")),
            "{probe:?} -> {hits:?}"
        );
    }
    let hits = scan::crate_source_hits(
        "yomi-core",
        &[
            (
                "crates/yomi-core/src/inner.rs",
                "pub(crate) use std as s;\n",
            ),
            (
                "crates/yomi-core/src/lib.rs",
                "fn f() { self::inner::s::fs::read(\"x\"); }\n",
            ),
        ],
    );
    assert!(hits.iter().any(|item| item.contains("std::fs")), "{hits:?}");
    let hits = scan::crate_source_hits(
        "yomi-core",
        &[
            (
                "crates/yomi-core/src/inner.rs",
                "pub(crate) use std as s;\n",
            ),
            (
                "crates/yomi-core/src/child.rs",
                "fn f() { super::inner::s::env::var(\"x\"); }\n",
            ),
        ],
    );
    assert!(
        hits.iter().any(|item| item.contains("std::env")),
        "{hits:?}"
    );
    let hits = scan::crate_source_hits(
        "yomi-core",
        &[
            (
                "crates/yomi-core/src/inner.rs",
                "pub(crate) use std as s;\n",
            ),
            (
                "crates/yomi-core/src/lib.rs",
                "use crate::inner::*;\nfn f() { s::fs::read(\"x\"); }\n",
            ),
        ],
    );
    assert!(hits.iter().any(|item| item.contains("std::fs")), "{hits:?}");
    clean(&scan::crate_source_hits(
        "yomi-core",
        &[
            (
                "crates/yomi-core/src/inner.rs",
                "pub(crate) use std as s;\n",
            ),
            (
                "crates/yomi-core/src/lib.rs",
                "use crate::other::*;\nfn f() { s::fs::read(\"x\"); }\n",
            ),
        ],
    ));
}
