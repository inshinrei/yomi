use std::collections::HashSet;

use yomi_prim::Counter;

use crate::{CappedInterner, VocabSymbol};

fn soak_n() -> usize {
    if cfg!(miri) { 32 } else { 50_000 }
}

#[test]
fn intern_reuses_existing_symbols() {
    let mut intern = CappedInterner::with_cap(8);
    let first = intern.intern("collection");
    let second = intern.intern("collection");
    assert_eq!(first, second);
    assert!(matches!(first, VocabSymbol::Interned(_)));
    assert_eq!(intern.resolve(&first), "collection");
    assert_eq!(intern.len(), 1);
    assert_eq!(intern.count(Counter::InternerFull), 0);
}

#[test]
fn empty_string_interns_and_resolves() {
    let mut intern = CappedInterner::with_cap(4);
    let first = intern.intern("");
    let second = intern.intern("");
    assert_eq!(first, second);
    assert!(matches!(first, VocabSymbol::Interned(_)));
    assert_eq!(intern.resolve(&first), "");
    assert_eq!(intern.len(), 1);
    assert_eq!(intern.interned_bytes(), 0);
}

#[test]
fn zero_cap_falls_back() {
    let mut intern = CappedInterner::with_cap(0);
    let symbol = intern.intern("collection");
    assert!(matches!(symbol, VocabSymbol::Fallback(_)));
    assert_eq!(intern.resolve(&symbol), "collection");
    assert_eq!(intern.len(), 0);
    assert_eq!(intern.count(Counter::InternerFull), 1);
}

#[test]
fn overflow_falls_back_without_growing_rodeo() {
    let mut intern = CappedInterner::with_cap(4);
    for i in 0..4 {
        let symbol = intern.intern(&format!("k{i}"));
        assert!(matches!(symbol, VocabSymbol::Interned(_)));
    }
    assert_eq!(intern.len(), 4);
    let again = intern.intern("k0");
    assert!(matches!(again, VocabSymbol::Interned(_)));
    assert_eq!(intern.count(Counter::InternerFull), 0);

    let overflow = intern.intern("overflow-user-string");
    assert!(matches!(overflow, VocabSymbol::Fallback(_)));
    assert_eq!(intern.resolve(&overflow), "overflow-user-string");
    assert_eq!(intern.len(), 4);
    assert_eq!(intern.count(Counter::InternerFull), 1);

    let overflow_again = intern.intern("another-overflow");
    assert!(!intern.symbols_eq(&overflow, &overflow_again));
    assert!(intern.symbol_eq_str(&overflow, "overflow-user-string"));
    assert_eq!(intern.count(Counter::InternerFull), 2);
}

#[test]
fn long_strings_respect_the_byte_cap() {
    let mut intern = CappedInterner::with_limits(64, 1_024);
    let long = "x".repeat(1_024);
    let first = intern.intern(&long);
    assert!(matches!(first, VocabSymbol::Interned(_)));
    assert_eq!(intern.interned_bytes(), 1_024);
    let second = intern.intern(&"y".repeat(1_024));
    assert!(matches!(second, VocabSymbol::Fallback(_)));
    assert_eq!(intern.resolve(&second), "y".repeat(1_024));
    assert_eq!(intern.len(), 1);
    assert_eq!(intern.interned_bytes(), 1_024);
    assert!(intern.interned_bytes() <= intern.byte_cap());
    assert_eq!(intern.count(Counter::InternerFull), 1);
    let huge = intern.intern(&"z".repeat(1_048_576));
    assert!(matches!(huge, VocabSymbol::Fallback(_)));
    assert_eq!(intern.len(), 1);
    assert_eq!(intern.interned_bytes(), 1_024);
}

#[test]
fn equality_and_hash_follow_symbol_identity() {
    let mut intern = CappedInterner::with_cap(2);
    let a = intern.intern("mime");
    let b = intern.intern("mime");
    let c = intern.intern("field");
    assert_eq!(a, b);
    assert_ne!(a, c);
    let mut set = HashSet::new();
    set.insert(a.clone());
    set.insert(b);
    set.insert(c);
    assert_eq!(set.len(), 2);

    let _ = intern.intern("x");
    let fallback = intern.intern("long-fallback-value");
    let fallback_same =
        VocabSymbol::Fallback(compact_str::CompactString::from("long-fallback-value"));
    assert_eq!(fallback, fallback_same);
    assert!(intern.symbols_eq(&fallback, &fallback_same));
}

#[test]
fn fifty_thousand_distinct_strings_stay_capped() {
    let mut intern = CappedInterner::new();
    for i in 0..soak_n() {
        let text = format!("user-{i}");
        let symbol = intern.intern(&text);
        assert_eq!(intern.resolve(&symbol), text);
        assert!(intern.len() <= crate::DEFAULT_INTERNER_CAP);
        assert!(intern.interned_bytes() <= intern.byte_cap());
    }
    if soak_n() > crate::DEFAULT_INTERNER_CAP {
        assert_eq!(intern.len(), crate::DEFAULT_INTERNER_CAP);
        assert!(intern.count(Counter::InternerFull) > 0);
    }
}
