//! What Firebase said about a token, kept in memory by the token's SHA-256.

use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex};

use lru::LruCache;

use crate::clock::Clock;
use crate::limits::{NOT_OURS_TTL_SECS, TOKEN_CACHE_ENTRIES};

/// SHA-256 of a push token. The token itself is never kept.
pub type TokenHash = [u8; 32];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Known {
    /// Our Firebase project accepts the token. No expiry.
    Ours,
    /// Firebase said the token is not ours (cached for a day).
    NotOurs,
}

#[derive(Clone, Copy)]
enum Entry {
    Ours,
    NotOurs { until: u64 },
}

pub struct TokenCache {
    inner: Mutex<LruCache<TokenHash, Entry>>,
    clock: Arc<dyn Clock>,
}

impl TokenCache {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self::with_capacity(clock, TOKEN_CACHE_ENTRIES)
    }

    pub fn with_capacity(clock: Arc<dyn Clock>, entries: usize) -> Self {
        let cap = NonZeroUsize::new(entries.max(1)).unwrap_or(NonZeroUsize::MIN);
        Self {
            inner: Mutex::new(LruCache::new(cap)),
            clock,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, LruCache<TokenHash, Entry>> {
        // A panic while the lock is held leaves a consistent map: each operation is one call.
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn get(&self, key: &TokenHash) -> Option<Known> {
        let now = self.clock.now();
        let mut map = self.lock();
        match map.get(key).copied() {
            Some(Entry::Ours) => Some(Known::Ours),
            Some(Entry::NotOurs { until }) if now < until => Some(Known::NotOurs),
            Some(Entry::NotOurs { .. }) => {
                map.pop(key);
                None
            }
            None => None,
        }
    }

    pub fn set(&self, key: TokenHash, known: Known) {
        let entry = match known {
            Known::Ours => Entry::Ours,
            Known::NotOurs => Entry::NotOurs {
                until: self.clock.now().saturating_add(NOT_OURS_TTL_SECS),
            },
        };
        self.lock().put(key, entry);
    }

    pub fn remove(&self, key: &TokenHash) {
        self.lock().pop(key);
    }

    pub fn len(&self) -> usize {
        self.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::ManualClock;

    fn key(n: u32) -> TokenHash {
        let mut k = [0u8; 32];
        k[..4].copy_from_slice(&n.to_be_bytes());
        k
    }

    #[test]
    fn not_ours_expires_after_a_day_ours_never() {
        let clock = Arc::new(ManualClock::new(1_000));
        let c = TokenCache::new(clock.clone());
        c.set(key(1), Known::Ours);
        c.set(key(2), Known::NotOurs);
        clock.advance(NOT_OURS_TTL_SECS - 1);
        assert_eq!(c.get(&key(2)), Some(Known::NotOurs));
        clock.advance(1);
        assert_eq!(c.get(&key(2)), None);
        clock.advance(10 * NOT_OURS_TTL_SECS);
        assert_eq!(c.get(&key(1)), Some(Known::Ours));
    }

    #[test]
    fn least_recently_used_leaves_first() {
        let clock = Arc::new(ManualClock::new(0));
        let c = TokenCache::with_capacity(clock, 3);
        for n in 0..3 {
            c.set(key(n), Known::Ours);
        }
        assert!(c.get(&key(0)).is_some());
        c.set(key(3), Known::Ours);
        assert_eq!(c.len(), 3);
        assert!(c.get(&key(1)).is_none());
        assert!(c.get(&key(0)).is_some());
        c.remove(&key(0));
        assert!(c.get(&key(0)).is_none());
    }

    #[test]
    fn default_capacity_is_the_constant() {
        let c = TokenCache::new(Arc::new(ManualClock::new(0)));
        for n in 0..(TOKEN_CACHE_ENTRIES as u32 + 10) {
            c.set(key(n), Known::NotOurs);
        }
        assert_eq!(c.len(), TOKEN_CACHE_ENTRIES);
    }
}
