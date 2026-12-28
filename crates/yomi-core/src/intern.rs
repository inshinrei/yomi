use compact_str::CompactString;
use lasso::{Rodeo, Spur};
use yomi_prim::Counter;

pub const DEFAULT_INTERNER_CAP: usize = 4_096;
pub const DEFAULT_INTERNER_BYTES: usize = 256 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum VocabSymbol {
    Interned(Spur),
    Fallback(CompactString),
}

pub struct CappedInterner {
    rodeo: Rodeo,
    cap: usize,
    byte_cap: usize,
    interned_bytes: usize,
    full: u64,
}

impl Default for CappedInterner {
    fn default() -> Self {
        Self::new()
    }
}

impl CappedInterner {
    pub fn new() -> Self {
        Self::with_limits(DEFAULT_INTERNER_CAP, DEFAULT_INTERNER_BYTES)
    }

    pub fn with_cap(cap: usize) -> Self {
        Self::with_limits(cap, DEFAULT_INTERNER_BYTES)
    }

    pub fn with_limits(cap: usize, byte_cap: usize) -> Self {
        Self {
            rodeo: Rodeo::new(),
            cap,
            byte_cap,
            interned_bytes: 0,
            full: 0,
        }
    }

    pub fn cap(&self) -> usize {
        self.cap
    }

    pub fn byte_cap(&self) -> usize {
        self.byte_cap
    }

    pub fn interned_bytes(&self) -> usize {
        self.interned_bytes
    }

    pub fn len(&self) -> usize {
        self.rodeo.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rodeo.is_empty()
    }

    pub fn count(&self, counter: Counter) -> u64 {
        match counter {
            Counter::InternerFull => self.full,
            _ => 0,
        }
    }

    pub fn intern(&mut self, text: &str) -> VocabSymbol {
        if let Some(spur) = self.rodeo.get(text) {
            return VocabSymbol::Interned(spur);
        }
        let next_bytes = self.interned_bytes.saturating_add(text.len());
        if self.rodeo.len() >= self.cap || next_bytes > self.byte_cap {
            self.full = self.full.saturating_add(1);
            return VocabSymbol::Fallback(CompactString::from(text));
        }
        self.interned_bytes = next_bytes;
        VocabSymbol::Interned(self.rodeo.get_or_intern(text))
    }

    pub fn resolve<'a>(&'a self, symbol: &'a VocabSymbol) -> &'a str {
        match symbol {
            VocabSymbol::Interned(spur) => self.rodeo.resolve(spur),
            VocabSymbol::Fallback(text) => text.as_str(),
        }
    }

    pub fn symbols_eq(&self, left: &VocabSymbol, right: &VocabSymbol) -> bool {
        self.resolve(left) == self.resolve(right)
    }

    pub fn symbol_eq_str(&self, symbol: &VocabSymbol, text: &str) -> bool {
        self.resolve(symbol) == text
    }

    pub(crate) fn sorted_vocab(&self) -> Vec<&str> {
        let mut words: Vec<&str> = self.rodeo.iter().map(|(_, text)| text).collect();
        words.sort_unstable();
        words
    }
}

const _: () = {
    assert!(core::mem::size_of::<Spur>() == 4);
    assert!(core::mem::align_of::<Spur>() == 4);
};

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(core::mem::size_of::<VocabSymbol>() == 24);
    assert!(core::mem::align_of::<VocabSymbol>() == 8);
};

#[cfg(target_pointer_width = "32")]
const _: () = {
    assert!(core::mem::size_of::<VocabSymbol>() == 12);
    assert!(core::mem::align_of::<VocabSymbol>() == 4);
};
