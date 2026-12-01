//! Bounded in-memory memoization with single-flight: concurrent callers asking for the same
//! key share one computation instead of each doing the work, and results stay in a
//! size-bounded LRU.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::sync::{Arc, Mutex};

/// Entries (key, value, size), most recently used at the back, and their total size.
struct Lru<V> {
    entries: VecDeque<(String, V, usize)>,
    total: usize,
}

pub struct Memo<V> {
    budget: usize,
    lru: Mutex<Lru<V>>,
    flights: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

impl<V: Clone> Memo<V> {
    /// `budget` is the sum of entry sizes kept (the unit is the caller's: bytes, entries…).
    pub fn new(budget: usize) -> Self {
        Self {
            budget,
            lru: Mutex::new(Lru {
                entries: VecDeque::new(),
                total: 0,
            }),
            flights: Mutex::new(HashMap::new()),
        }
    }

    pub fn get(&self, key: &str) -> Option<V> {
        let mut g = self.lru.lock().unwrap();
        let i = g.entries.iter().position(|(k, _, _)| k == key)?;
        let e = g.entries.remove(i)?;
        let v = e.1.clone();
        g.entries.push_back(e);
        Some(v)
    }

    fn put(&self, key: &str, v: V, size: usize) {
        if size > self.budget {
            return;
        }
        let mut g = self.lru.lock().unwrap();
        if let Some(i) = g.entries.iter().position(|(k, _, _)| k == key) {
            let old = g.entries.remove(i).expect("entry");
            g.total -= old.2;
        }
        g.entries.push_back((key.to_string(), v, size));
        g.total += size;
        while g.total > self.budget {
            let Some(old) = g.entries.pop_front() else { break };
            g.total -= old.2;
        }
    }

    /// The cached value for `key`, or the result of `compute` (run at most once at a time
    /// per key). Errors are not cached.
    pub async fn get_or_try<E, Fut>(
        &self,
        key: &str,
        size: impl FnOnce(&V) -> usize,
        compute: impl FnOnce() -> Fut,
    ) -> Result<V, E>
    where
        Fut: Future<Output = Result<V, E>>,
    {
        if let Some(v) = self.get(key) {
            return Ok(v);
        }
        let flight = self
            .flights
            .lock()
            .unwrap()
            .entry(key.to_string())
            .or_default()
            .clone();
        let res = {
            let _turn = flight.lock().await;
            match self.get(key) {
                Some(v) => Ok(v),
                None => compute().await.inspect(|v| self.put(key, v.clone(), size(v))),
            }
        };
        let mut f = self.flights.lock().unwrap();
        // the map's reference and ours: nobody else is waiting
        if Arc::strong_count(&flight) == 2 {
            f.remove(key);
        }
        res
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn concurrent_callers_share_one_computation() {
        let memo = Arc::new(Memo::<u32>::new(10));
        let runs = Arc::new(AtomicUsize::new(0));
        let mut tasks = Vec::new();
        for _ in 0..20 {
            let (memo, runs) = (memo.clone(), runs.clone());
            tasks.push(tokio::spawn(async move {
                memo.get_or_try("k", |_| 1, || async {
                    runs.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
                    Ok::<_, ()>(7)
                })
                .await
            }));
        }
        for t in tasks {
            assert_eq!(t.await.unwrap(), Ok(7));
        }
        assert_eq!(runs.load(Ordering::SeqCst), 1);
        assert!(memo.flights.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn evicts_least_recently_used_and_skips_oversized() {
        let memo = Memo::<&'static str>::new(2);
        for k in ["a", "b"] {
            memo.get_or_try(k, |_| 1, || async { Ok::<_, ()>(k) }).await.unwrap();
        }
        assert_eq!(memo.get("a"), Some("a")); // "a" is now the most recent
        memo.get_or_try("c", |_| 1, || async { Ok::<_, ()>("c") }).await.unwrap();
        assert_eq!(memo.get("b"), None);
        assert_eq!(memo.get("a"), Some("a"));
        memo.get_or_try("big", |_| 3, || async { Ok::<_, ()>("big") }).await.unwrap();
        assert_eq!(memo.get("big"), None);
        assert_eq!(memo.get("c"), Some("c"));
    }

    #[tokio::test]
    async fn errors_are_not_cached() {
        let memo = Memo::<u32>::new(4);
        assert_eq!(memo.get_or_try("k", |_| 1, || async { Err::<u32, _>("no") }).await, Err("no"));
        assert_eq!(memo.get_or_try("k", |_| 1, || async { Ok::<_, &str>(1) }).await, Ok(1));
    }
}
