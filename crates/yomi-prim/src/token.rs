pub struct TokenBucket {
    capacity: u32,
    cap_milli: u64,
    tokens: u64,
    refill_per_sec: u32,
    last_ms: u64,
    blocked_until_ms: u64,
}

impl TokenBucket {
    pub fn new(capacity: u32, refill_per_sec: u32, now_ms: u64) -> Self {
        let cap_milli = u64::from(capacity).saturating_mul(1000);
        Self {
            capacity,
            cap_milli,
            tokens: cap_milli,
            refill_per_sec,
            last_ms: now_ms,
            blocked_until_ms: 0,
        }
    }

    #[inline]
    pub fn try_take(&mut self, cost: u32, now_ms: u64) -> Result<(), u64> {
        if cost > self.capacity {
            return Err(u64::MAX);
        }
        if now_ms < self.blocked_until_ms {
            return Err(self.blocked_until_ms - now_ms);
        }
        self.refill(now_ms);
        if cost == 0 {
            return Ok(());
        }
        let need = u64::from(cost).saturating_mul(1000);
        if self.tokens >= need {
            self.tokens -= need;
            return Ok(());
        }
        if self.refill_per_sec == 0 {
            return Err(u64::MAX);
        }
        let deficit = need - self.tokens;
        let rate = u64::from(self.refill_per_sec);
        Err(deficit.saturating_add(rate - 1) / rate)
    }

    pub fn apply_retry_after(&mut self, retry_after_ms: u64, now_ms: u64) {
        let deadline = now_ms.saturating_add(retry_after_ms);
        if deadline > self.blocked_until_ms {
            self.blocked_until_ms = deadline;
        }
    }

    fn refill(&mut self, now_ms: u64) {
        if now_ms < self.last_ms {
            return;
        }
        let start = self.last_ms.max(self.blocked_until_ms);
        let elapsed = now_ms.saturating_sub(start);
        if elapsed > 0 && self.refill_per_sec > 0 {
            let add = u128::from(elapsed).saturating_mul(u128::from(self.refill_per_sec));
            let sum = u128::from(self.tokens).saturating_add(add);
            self.tokens = if sum >= u128::from(self.cap_milli) {
                self.cap_milli
            } else {
                sum as u64
            };
        }
        self.last_ms = now_ms;
    }
}

#[cfg(test)]
mod tests {
    use super::TokenBucket;

    #[test]
    fn refill_block_and_oversize_cost() {
        let mut bucket = TokenBucket::new(10, 1000, 0);
        for _ in 0..10 {
            assert_eq!(bucket.try_take(1, 0), Ok(()));
        }
        assert_eq!(bucket.try_take(1, 0), Err(1));
        assert_eq!(bucket.try_take(1, 1), Ok(()));
        assert_eq!(bucket.try_take(1, 0), Err(1));

        let mut bucket = TokenBucket::new(10, 1000, 0);
        assert_eq!(bucket.try_take(11, 0), Err(u64::MAX));
        assert_eq!(bucket.try_take(1, 0), Ok(()));

        let mut bucket = TokenBucket::new(10, 1000, 0);
        bucket.apply_retry_after(50, 0);
        assert_eq!(bucket.try_take(11, 0), Err(u64::MAX));

        let mut bucket = TokenBucket::new(10, 1000, 0);
        assert_eq!(bucket.try_take(10, 0), Ok(()));
        assert_eq!(bucket.try_take(1, 0), Err(1));

        let mut bucket = TokenBucket::new(1, 1, 0);
        assert_eq!(bucket.try_take(1, 0), Ok(()));
        assert_eq!(bucket.try_take(1, 0), Err(1000));
        assert_eq!(bucket.try_take(1, 999), Err(1));
        assert_eq!(bucket.try_take(1, 1000), Ok(()));

        let mut bucket = TokenBucket::new(1, 0, 0);
        assert_eq!(bucket.try_take(1, 0), Ok(()));
        assert_eq!(bucket.try_take(1, 0), Err(u64::MAX));
        assert_eq!(bucket.try_take(1, 1_000_000), Err(u64::MAX));

        let mut bucket = TokenBucket::new(1, 0, 0);
        assert_eq!(bucket.try_take(0, 0), Ok(()));
        assert_eq!(bucket.try_take(1, 0), Ok(()));

        let mut bucket = TokenBucket::new(0, 10, 0);
        assert_eq!(bucket.try_take(1, 0), Err(u64::MAX));
        assert_eq!(bucket.try_take(0, 0), Ok(()));

        let mut bucket = TokenBucket::new(1, 1000, 0);
        assert_eq!(bucket.try_take(1, 0), Ok(()));
        bucket.apply_retry_after(50, 0);
        assert_eq!(bucket.try_take(1, 49), Err(1));
        assert_eq!(bucket.try_take(1, 50), Err(1));
        assert_eq!(bucket.try_take(1, 51), Ok(()));

        let mut bucket = TokenBucket::new(10, 1000, 0);
        bucket.apply_retry_after(100, 0);
        bucket.apply_retry_after(10, 50);
        assert_eq!(bucket.try_take(1, 99), Err(1));
        assert_eq!(bucket.try_take(1, 100), Ok(()));

        let mut bucket = TokenBucket::new(10, 1000, 0);
        bucket.apply_retry_after(5, 0);
        assert_eq!(bucket.try_take(0, 0), Err(5));
    }
}
