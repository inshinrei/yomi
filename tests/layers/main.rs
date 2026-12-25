mod scan;
mod std_ban;

pub(crate) fn hit(hits: &[String], needle: &str) {
    assert!(
        hits.iter().any(|item| item.contains(needle)),
        "{hits:?} missing {needle}"
    );
}

pub(crate) fn clean(hits: &[String]) {
    assert!(hits.is_empty(), "{hits:?}");
}

struct Dir(std::path::PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn upward_import_fails() {
    let src = "fn f<'a>(x: &'a str) {\n    use yomi_core::Foo;\n}\n";
    hit(&scan::source_hits("yomi-prim", "a.rs", src), "yomi-core");
}

#[test]
fn sideways_import_fails() {
    hit(
        &scan::source_hits("yomi-core", "a.rs", "use yomi_storage::Item;\n"),
        "yomi-storage",
    );
}

#[test]
fn lower_import_passes() {
    clean(&scan::source_hits(
        "yomi-core",
        "a.rs",
        "use yomi_prim::Item;\n",
    ));
    let manifest = "[dependencies]\nyomi_prim = { path = \"../yomi-prim\" }\n";
    clean(&scan::manifest_hits("yomi-core", "a.toml", manifest));
}

#[test]
fn l0b_to_l0a_passes() {
    clean(&scan::source_hits(
        "yomi-id",
        "a.rs",
        "use yomi_prim::Item;\n",
    ));
}

#[test]
fn production_depending_on_harness_fails() {
    hit(
        &scan::source_hits("yomi-core", "a.rs", "use yomi_bench::Bench;\n"),
        "yomi-bench",
    );
}

#[test]
fn harness_depending_on_production_passes() {
    clean(&scan::source_hits(
        "yomi-bench",
        "a.rs",
        "use yomi_prim::Item;\n",
    ));
}

#[test]
fn harness_depending_on_harness_passes() {
    clean(&scan::source_hits(
        "yomi-bench",
        "a.rs",
        "use yomi_sim::Sim;\n",
    ));
}

#[test]
fn forbidden_crate_in_l1_manifest_fails() {
    let manifest = "[dependencies]\ntokio = \"1\"\n";
    hit(
        &scan::manifest_hits("yomi-core", "a.toml", manifest),
        "tokio",
    );
}

#[test]
fn forbidden_crate_in_l4_manifest_passes() {
    let manifest = "[dependencies]\ntokio = \"1\"\n";
    clean(&scan::manifest_hits("yomi-web", "a.toml", manifest));
}

#[test]
fn package_field_and_dep_table_name_the_crate() {
    let inline = "[dependencies]\nrenamed = { package = \"tokio\", version = \"1\" }\n";
    hit(
        &scan::manifest_hits("yomi-storage", "a.toml", inline),
        "tokio",
    );
    let table = "[dependencies.tokio]\nversion = \"1\"\n";
    hit(
        &scan::manifest_hits("yomi-storage", "a.toml", table),
        "tokio",
    );
    let target = "[target.'cfg(unix)'.dependencies]\nyomi-core = { path = \"x\" }\n";
    hit(
        &scan::manifest_hits("yomi-prim", "a.toml", target),
        "yomi-core",
    );
    let dev = "[dev-dependencies]\nyomi-core = { path = \"x\" }\n";
    hit(
        &scan::manifest_hits("yomi-prim", "a.toml", dev),
        "yomi-core",
    );
    let profile = "[profile.release]\nlto = \"fat\"\n[workspace]\nmembers = [\"crates/*\"]\n";
    clean(&scan::manifest_hits("yomi-core", "a.toml", profile));
}

#[test]
fn commented_out_import_does_not_count() {
    let src = "// use yomi_core::Foo;\n/* outer /* inner */ use yomi_storage::Bar; */\nfn f() {}\n";
    clean(&scan::source_hits("yomi-prim", "a.rs", src));
}

#[test]
fn import_inside_string_or_char_does_not_count() {
    let src = concat!(
        "fn f() {\n",
        "    let _s = \"use yomi_core::Foo\";\n",
        "    let _c = '*';\n",
        "    let _q = '\\'';\n",
        "    let _b = b'/' ;\n",
        "    let _r = r#\"say \"hi\" yomi_storage::Bar\"#;\n",
        "    let _bs = b\"yomi_query::Q\";\n",
        "    let _cs = c\"yomi_net::N\";\n",
        "    let _br = br#\"yomi_auth::A\"#;\n",
        "    let _cr = cr#\"yomi_outbox::O\"#;\n",
        "}\n",
    );
    clean(&scan::source_hits("yomi-prim", "a.rs", src));
}

#[test]
fn comment_open_inside_a_string_does_not_hide_a_real_import() {
    let src = "const S: &str = \"/*\";\nuse yomi_core::Foo;\n";
    hit(&scan::source_hits("yomi-prim", "a.rs", src), "yomi-core");
}

#[test]
fn unknown_crate_name_fails() {
    let manifest = "[dependencies]\nyomi-no-such = \"0.1\"\n";
    hit(
        &scan::manifest_hits("yomi-prim", "a.toml", manifest),
        "yomi-no-such",
    );
    hit(
        &scan::source_hits("yomi-prim", "a.rs", "use yomi_no_such::Foo;\n"),
        "yomi-no-such",
    );
}

#[test]
fn cargo_tree_tokio_under_l1_fails() {
    let tree = "yomi-core v0.0.0 (/tmp/yomi-core)\n└── tokio v1.2.3\n";
    hit(&scan::tree_hits("yomi-core", "tree", tree), "tokio");
}

#[test]
fn violation_list_is_sorted_and_names_each_hit() {
    let manifest = "[dependencies]\ntokio = \"1\"\nyomi-core = { path = \"x\" }\n";
    let hits = scan::manifest_hits("yomi-prim", "a.toml", manifest);
    let mut sorted = hits.clone();
    sorted.sort();
    assert_eq!(hits, sorted);
    hit(&hits, "tokio");
    hit(&hits, "yomi-core");
    assert!(hits.len() >= 2, "{hits:?}");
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
fn extern_crate_without_path_fails() {
    hit(
        &scan::source_hits("yomi-prim", "a.rs", "extern crate yomi_core;\n"),
        "yomi-core",
    );
    hit(
        &scan::source_hits("yomi-prim", "a.rs", "extern crate r#yomi_core;\n"),
        "yomi-core",
    );
    clean(&scan::source_hits(
        "yomi-prim",
        "a.rs",
        "// extern crate yomi_core;\n",
    ));
}

#[test]
fn include_and_path_outside_the_crate_fail() {
    let place = "crates/yomi-prim/src/lib.rs";
    hit(
        &scan::source_hits(
            "yomi-prim",
            place,
            "include!(\"../../yomi-core/src/lib.rs\");\n",
        ),
        "include outside",
    );
    hit(
        &scan::source_hits(
            "yomi-prim",
            place,
            "include!(r#\"../../yomi-core/src/lib.rs\"#);\n",
        ),
        "include outside",
    );
    hit(
        &scan::source_hits(
            "yomi-prim",
            place,
            "#[path = \"../../yomi-core/src/lib.rs\"]\nmod stolen;\n",
        ),
        "path outside",
    );
    hit(
        &scan::source_hits(
            "yomi-prim",
            place,
            "#[cfg_attr(unix, path = \"../../yomi-core/src/lib.rs\")]\nmod stolen;\n",
        ),
        "path outside",
    );
    hit(
        &scan::source_hits("yomi-prim", place, "include!(path);\n"),
        "include target not a literal",
    );
    hit(
        &scan::source_hits("yomi-prim", place, "#[path = path_name]\nmod stolen;\n"),
        "path target not a literal",
    );
    hit(
        &scan::source_hits("yomi-prim", place, "include!(\"/etc/passwd\");\n"),
        "include outside",
    );
    hit(
        &scan::source_hits(
            "yomi-prim",
            place,
            "mod inline { include!(\"../../yomi-core/src/lib.rs\"); }\n",
        ),
        "include outside",
    );
}

#[test]
fn include_str_and_include_bytes_outside_the_crate_fail() {
    let place = "crates/yomi-prim/src/lib.rs";
    hit(
        &scan::source_hits(
            "yomi-prim",
            place,
            "let _ = include_str!(\"../../yomi-core/src/lib.rs\");\n",
        ),
        "include outside",
    );
    hit(
        &scan::source_hits(
            "yomi-prim",
            place,
            "let _ = include_bytes!(\"../../yomi-core/src/lib.rs\");\n",
        ),
        "include outside",
    );
    hit(
        &scan::source_hits(
            "yomi-prim",
            place,
            "#[doc = include_str!(\"../../yomi-core/src/lib.rs\")]\nfn f() {}\n",
        ),
        "include outside",
    );
    hit(
        &scan::source_hits("yomi-prim", place, "let _ = include_str!(path);\n"),
        "include target not a literal",
    );
    clean(&scan::source_hits(
        "yomi-prim",
        place,
        "let _ = include_str!(\"sibling.txt\");\nlet _ = include_bytes!(\"sibling.bin\");\n",
    ));
    clean(&scan::source_hits(
        "yomi-prim",
        place,
        "fn f() { let _ = \"include_str!(\\\"../../yomi-core/src/lib.rs\\\")\"; }\n",
    ));
}

#[test]
fn symlink_targets_outside_the_crate_fail() {
    let root = std::env::temp_dir().join(format!("yomi-link-{}", std::process::id()));
    let _dir = Dir(root.clone());
    let _ = std::fs::remove_dir_all(&root);
    let prim = root.join("crates/yomi-prim/src");
    let core = root.join("crates/yomi-core/src");
    std::fs::create_dir_all(&prim).unwrap();
    std::fs::create_dir_all(&core).unwrap();
    let core_lib = core.join("lib.rs");
    std::fs::write(&core_lib, "fn stolen() {}\n").unwrap();
    std::os::unix::fs::symlink(&core_lib, prim.join("stolen.rs")).unwrap();
    std::os::unix::fs::symlink(&core, prim.join("other")).unwrap();
    std::os::unix::fs::symlink(&core_lib, prim.join("note.txt")).unwrap();
    let real = prim.join("real.rs");
    std::fs::write(&real, "fn local() {}\n").unwrap();
    std::os::unix::fs::symlink(&real, prim.join("inside.rs")).unwrap();
    let place = "crates/yomi-prim/src/lib.rs";
    hit(
        &scan::source_hits_rooted("yomi-prim", place, "mod stolen;\n", Some(&root)),
        "mod outside",
    );
    hit(
        &scan::source_hits_rooted(
            "yomi-prim",
            place,
            "#[path = \"other/lib.rs\"]\nmod kept;\n",
            Some(&root),
        ),
        "path outside",
    );
    hit(
        &scan::source_hits_rooted(
            "yomi-prim",
            place,
            "let _ = include_str!(\"note.txt\");\n",
            Some(&root),
        ),
        "include outside",
    );
    clean(&scan::source_hits_rooted(
        "yomi-prim",
        place,
        "mod inside;\n",
        Some(&root),
    ));
}

#[test]
fn include_inside_the_crate_passes() {
    let place = "crates/yomi-prim/src/lib.rs";
    clean(&scan::source_hits(
        "yomi-prim",
        place,
        "include!(\"sibling.rs\");\n#[path = \"sub.rs\"]\nmod sub;\n",
    ));
    clean(&scan::source_hits(
        "yomi-prim",
        "crates/yomi-prim/tests/probe.rs",
        "include!(\"../src/lib.rs\");\n",
    ));
    clean(&scan::source_hits(
        "yomi-prim",
        place,
        "fn f() { let _ = \"include!(\\\"../../yomi-core/src/lib.rs\\\")\"; }\n",
    ));
}

#[test]
fn workspace_renamed_dev_dep_in_l1_fails() {
    let root = "[workspace.dependencies]\ndb = { package = \"rusqlite\", version = \"0.32\" }\n";
    let ws = scan::workspace_packages(root);
    for member in [
        "[dev-dependencies]\ndb.workspace = true\n",
        "[dev-dependencies]\ndb = { workspace = true }\n",
        "[build-dependencies]\ndb = { workspace = true }\n",
        "[target.'cfg(unix)'.dev-dependencies]\ndb = { workspace = true }\n",
    ] {
        hit(
            &scan::manifest_hits_with("yomi-core", "crates/yomi-core/Cargo.toml", member, &ws),
            "rusqlite",
        );
    }
}

#[test]
fn this_repo_has_no_layer_hits() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    clean(&scan::live_hits(&root));
}
