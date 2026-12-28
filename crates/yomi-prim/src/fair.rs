use alloc::collections::VecDeque;

use crate::policy::{Counter, Full};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Lane {
    P0Interactive = 0,
    P1ActiveView = 1,
    P2Background = 2,
    P3Maintenance = 3,
}

pub struct FairScheduler<T> {
    lanes: [VecDeque<T>; 4],
    caps: [usize; 4],
    weights: [u8; 4],
    left: [u8; 4],
    occupied: u8,
    turn: u8,
    low_prio_dropped: u64,
}

impl<T> FairScheduler<T> {
    pub fn new(caps: [usize; 4], weights: [u8; 4]) -> Self {
        let weights = weights.map(|weight| if weight == 0 { 1 } else { weight });
        Self {
            lanes: [
                VecDeque::with_capacity(caps[0]),
                VecDeque::with_capacity(caps[1]),
                VecDeque::with_capacity(caps[2]),
                VecDeque::with_capacity(caps[3]),
            ],
            caps,
            weights,
            left: [0; 4],
            occupied: 0,
            turn: 0,
            low_prio_dropped: 0,
        }
    }

    #[inline]
    pub fn count(&self, counter: Counter) -> u64 {
        match counter {
            Counter::LowPrioDropped => self.low_prio_dropped,
            _ => 0,
        }
    }

    pub fn push(&mut self, lane: Lane, item: T) -> Result<(), Full<T>> {
        let index = lane as usize;
        if self.lanes[index].len() >= self.caps[index] {
            return Err(Full(item));
        }
        self.lanes[index].push_back(item);
        self.occupied |= 1u8 << index;
        Ok(())
    }

    pub fn push_or_drop(&mut self, lane: Lane, item: T) -> Result<(), Full<T>> {
        let index = lane as usize;
        if self.lanes[index].len() < self.caps[index] {
            return self.push(lane, item);
        }
        match lane {
            Lane::P0Interactive | Lane::P1ActiveView => Err(Full(item)),
            Lane::P2Background | Lane::P3Maintenance => {
                drop(item);
                self.low_prio_dropped = self.low_prio_dropped.saturating_add(1);
                Ok(())
            }
        }
    }

    pub fn queued(&self, lane: Lane) -> impl Iterator<Item = &T> {
        self.lanes[lane as usize].iter()
    }

    pub fn lane_len(&self, lane: Lane) -> usize {
        self.lanes[lane as usize].len()
    }

    pub fn pop_strict(&mut self) -> Option<(Lane, T)> {
        const ORDER: [Lane; 4] = [
            Lane::P0Interactive,
            Lane::P1ActiveView,
            Lane::P2Background,
            Lane::P3Maintenance,
        ];
        for lane in ORDER {
            let index = lane as usize;
            if let Some(item) = self.lanes[index].pop_front() {
                if self.lanes[index].is_empty() {
                    let mask = !(1u8 << index);
                    self.occupied &= mask;
                    self.turn &= mask;
                }
                return Some((lane, item));
            }
        }
        None
    }

    pub fn pop(&mut self) -> Option<(Lane, T)> {
        if self.occupied == 0 {
            return None;
        }
        if self.turn == 0 {
            self.open_round();
        }
        let bit = self.turn.trailing_zeros();
        let lane = lane_from(bit)?;
        let index = bit as usize;
        let item = match self.lanes[index].pop_front() {
            Some(item) => item,
            None => {
                let mask = !(1u8 << index);
                self.occupied &= mask;
                self.turn &= mask;
                return None;
            }
        };
        self.left[index] = self.left[index].saturating_sub(1);
        let mask = !(1u8 << index);
        if self.lanes[index].is_empty() {
            self.occupied &= mask;
            self.turn &= mask;
        } else if self.left[index] == 0 {
            self.turn &= mask;
        }
        Some((lane, item))
    }

    fn open_round(&mut self) {
        let mut bits = self.occupied;
        while bits != 0 {
            let lane = bits.trailing_zeros();
            if lane > 3 {
                self.turn = 0;
                return;
            }
            self.left[lane as usize] = self.weights[lane as usize];
            bits &= bits - 1;
        }
        self.turn = self.occupied;
    }
}

fn lane_from(bit: u32) -> Option<Lane> {
    match bit {
        0 => Some(Lane::P0Interactive),
        1 => Some(Lane::P1ActiveView),
        2 => Some(Lane::P2Background),
        3 => Some(Lane::P3Maintenance),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{FairScheduler, Lane};
    use crate::policy::{Counter, Full};
    use alloc::rc::Rc;
    use core::cell::Cell;

    #[test]
    fn credit_round_and_mid_round_admit() {
        let mut sched = FairScheduler::new([4, 4, 4, 4], [2, 1, 1, 1]);
        sched.push(Lane::P0Interactive, b'a').unwrap();
        sched.push(Lane::P0Interactive, b'b').unwrap();
        sched.push(Lane::P0Interactive, b'c').unwrap();
        sched.push(Lane::P1ActiveView, b'd').unwrap();
        assert_eq!(sched.pop(), Some((Lane::P0Interactive, b'a')));
        assert_eq!(sched.pop(), Some((Lane::P0Interactive, b'b')));
        assert_eq!(sched.pop(), Some((Lane::P1ActiveView, b'd')));
        assert_eq!(sched.pop(), Some((Lane::P0Interactive, b'c')));

        let mut sched = FairScheduler::new([4, 4, 4, 4], [1, 2, 1, 1]);
        sched.push(Lane::P1ActiveView, b'a').unwrap();
        sched.push(Lane::P1ActiveView, b'b').unwrap();
        assert_eq!(sched.pop(), Some((Lane::P1ActiveView, b'a')));
        sched.push(Lane::P0Interactive, b'z').unwrap();
        assert_eq!(sched.pop(), Some((Lane::P1ActiveView, b'b')));
        assert_eq!(sched.pop(), Some((Lane::P0Interactive, b'z')));
    }

    #[test]
    fn zero_weight_still_runs_low_lanes_first() {
        let mut sched = FairScheduler::new([1, 1, 1, 1], [0, 0, 0, 0]);
        sched.push(Lane::P2Background, b'a').unwrap();
        sched.push(Lane::P0Interactive, b'b').unwrap();
        assert_eq!(sched.pop(), Some((Lane::P0Interactive, b'b')));
        assert_eq!(sched.pop(), Some((Lane::P2Background, b'a')));
    }

    #[test]
    fn caps_drop_newest_low_lanes_only() {
        let mut sched = FairScheduler::new([1, 1, 1, 1], [1, 1, 1, 1]);
        assert_eq!(sched.push(Lane::P2Background, b'a'), Ok(()));
        assert_eq!(sched.push(Lane::P2Background, b'b'), Err(Full(b'b')));
        assert_eq!(sched.pop(), Some((Lane::P2Background, b'a')));
        assert_eq!(sched.push(Lane::P2Background, b'a'), Ok(()));
        assert_eq!(sched.push_or_drop(Lane::P2Background, b'c'), Ok(()));
        assert_eq!(sched.count(Counter::LowPrioDropped), 1);
        assert_eq!(sched.pop(), Some((Lane::P2Background, b'a')));
        assert_eq!(sched.pop(), None);
        assert_eq!(sched.push(Lane::P0Interactive, b'a'), Ok(()));
        assert_eq!(
            sched.push_or_drop(Lane::P0Interactive, b'b'),
            Err(Full(b'b'))
        );
        assert_eq!(sched.pop(), Some((Lane::P0Interactive, b'a')));
        assert_eq!(sched.push_or_drop(Lane::P2Background, b'a'), Ok(()));
        assert_eq!(sched.pop(), Some((Lane::P2Background, b'a')));

        let mut sched = FairScheduler::new([0, 0, 0, 0], [1, 1, 1, 1]);
        assert_eq!(sched.push(Lane::P3Maintenance, 1), Err(Full(1)));
        assert_eq!(sched.push_or_drop(Lane::P3Maintenance, 2), Ok(()));
        assert_eq!(sched.count(Counter::LowPrioDropped), 1);
        assert_eq!(sched.pop(), None);
    }

    #[test]
    fn drop_happens_inside_low_lane_push_or_drop() {
        let flag = Rc::new(Cell::new(0u32));
        let mut sched = FairScheduler::new([1, 1, 1, 1], [1, 1, 1, 1]);
        assert!(
            sched
                .push(Lane::P2Background, Watch(Rc::clone(&flag)))
                .is_ok()
        );
        assert_eq!(flag.get(), 0);
        assert!(
            sched
                .push_or_drop(Lane::P2Background, Watch(Rc::clone(&flag)))
                .is_ok()
        );
        assert_eq!(flag.get(), 1);

        let err = sched.push(Lane::P2Background, Watch(Rc::clone(&flag)));
        assert!(err.is_err());
        assert_eq!(flag.get(), 1);
        drop(err);
        assert_eq!(flag.get(), 2);

        let mut high = FairScheduler::new([1, 1, 1, 1], [1, 1, 1, 1]);
        assert!(
            high.push(Lane::P0Interactive, Watch(Rc::clone(&flag)))
                .is_ok()
        );
        let err = high.push_or_drop(Lane::P0Interactive, Watch(Rc::clone(&flag)));
        assert!(err.is_err());
        assert_eq!(flag.get(), 2);
        drop(err);
        assert_eq!(flag.get(), 3);
    }

    #[test]
    fn item_need_not_be_clone() {
        struct Item(u8);
        let mut sched = FairScheduler::new([1, 1, 1, 1], [1, 1, 1, 1]);
        assert!(sched.push(Lane::P1ActiveView, Item(4)).is_ok());
        assert!(matches!(sched.pop(), Some((Lane::P1ActiveView, Item(4)))));
    }

    #[test]
    fn pop_strict_prefers_lower_lanes() {
        let mut sched = FairScheduler::new([4, 4, 4, 4], [1, 1, 1, 1]);
        sched.push(Lane::P3Maintenance, b'd').unwrap();
        sched.push(Lane::P2Background, b'c').unwrap();
        sched.push(Lane::P1ActiveView, b'b').unwrap();
        sched.push(Lane::P0Interactive, b'a').unwrap();
        sched.push(Lane::P0Interactive, b'e').unwrap();
        assert_eq!(sched.pop_strict(), Some((Lane::P0Interactive, b'a')));
        assert_eq!(sched.pop_strict(), Some((Lane::P0Interactive, b'e')));
        assert_eq!(sched.pop_strict(), Some((Lane::P1ActiveView, b'b')));
        assert_eq!(sched.pop_strict(), Some((Lane::P2Background, b'c')));
        assert_eq!(sched.pop_strict(), Some((Lane::P3Maintenance, b'd')));
        assert_eq!(sched.pop_strict(), None);
        assert_eq!(sched.lane_len(Lane::P0Interactive), 0);
        assert!(sched.queued(Lane::P1ActiveView).next().is_none());
    }

    struct Watch(Rc<Cell<u32>>);

    impl Drop for Watch {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }
}
