use compact_str::CompactString;
use lasso::{Rodeo, Spur};
use yomi_prim::Counter;

pub const DEFAULT_INTERNER_CAP: usize = 4_096;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum VocabSymbol {
    Interned(Spur),
    Fallback(CompactString),
}

pub struct CappedInterner {
    rodeo: Rodeo,
    cap: usize,
    full: u64,
}

impl Default for CappedInterner {
    fn default() -> Self {
        Self::new()
    }
}

impl CappedInterner {
    pub fn new() -> Self {
        Self::with_cap(DEFAULT_INTERNER_CAP)
    }

    pub fn with_cap(cap: usize) -> Self {
        Self {
            rodeo: Rodeo::new(),
            cap,
            full: 0,
        }
    }

    pub fn cap(&self) -> usize {
        self.cap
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
        if self.rodeo.len() >= self.cap {
            self.full = self.full.saturating_add(1);
            return VocabSymbol::Fallback(CompactString::from(text));
        }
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
}

const _: () = {
    assert!(core::mem::size_of::<Spur>() == 4);
    assert!(core::mem::align_of::<Spur>() == 4);
    assert!(core::mem::size_of::<VocabSymbol>() <= 32);
};

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(core::mem::size_of::<CompactString>() == 24);
    assert!(core::mem::align_of::<CompactString>() == 8);
    assert!(core::mem::align_of::<VocabSymbol>() == 8);
};

#[cfg(target_pointer_width = "32")]
const _: () = {
    assert!(core::mem::size_of::<VocabSymbol>() <= 16);
    assert!(core::mem::align_of::<VocabSymbol>() == 4);
};
