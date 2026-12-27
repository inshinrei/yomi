use crate::LocalId;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BindOutcome<T> {
    Existing(LocalId<T>),
    Minted(LocalId<T>),
    Collapsed {
        winner: LocalId<T>,
        dropped: LocalId<T>,
    },
}

const _: () = {
    assert!(core::mem::size_of::<BindOutcome<()>>() == 24);
    assert!(core::mem::align_of::<BindOutcome<()>>() == 8);
};

impl<T> core::fmt::Debug for BindOutcome<T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Existing(id) => f.debug_tuple("Existing").field(id).finish(),
            Self::Minted(id) => f.debug_tuple("Minted").field(id).finish(),
            Self::Collapsed { winner, dropped } => f
                .debug_struct("Collapsed")
                .field("winner", winner)
                .field("dropped", dropped)
                .finish(),
        }
    }
}
