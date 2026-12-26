#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct CancelGen(u32);

impl CancelGen {
    #[allow(clippy::should_implement_trait)]
    #[inline]
    pub fn next(&mut self) -> Self {
        self.0 = self.0.wrapping_add(1);
        *self
    }

    #[inline]
    pub fn is_current(self, active: Self) -> bool {
        self == active
    }
}

#[cfg(test)]
mod tests {
    use super::CancelGen;

    #[test]
    fn next_wraps_and_current_is_equality() {
        let mut counter = CancelGen::default();
        let original = counter;
        let first = counter.next();
        assert_ne!(first, original);
        assert!(first.is_current(counter));
        let second = counter.next();
        assert_ne!(second, first);
        assert!(!first.is_current(counter));
        assert!(second.is_current(counter));
        let mut wrapped = CancelGen(u32::MAX);
        assert_eq!(wrapped.next(), CancelGen(0));
        assert!(CancelGen(0).is_current(wrapped));
    }
}
