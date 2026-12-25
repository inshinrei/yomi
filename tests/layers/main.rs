mod scan;

fn hit(hits: &[String], needle: &str) {
    assert!(
        hits.iter().any(|item| item.contains(needle)),
        "{hits:?} missing {needle}"
    );
}

fn clean(hits: &[String]) {
    assert!(hits.is_empty(), "{hits:?}");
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
fn harness_depending_on_harness_fails() {
    hit(
        &scan::source_hits("yomi-bench", "a.rs", "use yomi_sim::Sim;\n"),
        "yomi-sim",
    );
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
fn this_repo_has_no_layer_hits() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    clean(&scan::live_hits(&root));
}
