use super::{expires_at, lock_key, not_a_number, now_ms, CacheDriver};
use chyabrung_core::Result;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

struct Entry {
    value: String,
    expires: Option<i64>,
}

impl Entry {
    fn live(&self, now: i64) -> bool {
        self.expires.map_or(true, |e| e > now)
    }
}

#[derive(Default)]
pub(super) struct MemoryDriver {
    map: Mutex<HashMap<String, Entry>>,
    writes: AtomicU64,
}

type Map = HashMap<String, Entry>;

impl MemoryDriver {
    fn lock(&self) -> MutexGuard<'_, Map> {
        self.map.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn insert(&self, map: &mut Map, key: &str, value: String, expires: Option<i64>) {
        map.insert(key.to_string(), Entry { value, expires });
        if self.writes.fetch_add(1, Ordering::Relaxed) % 1024 == 1023 {
            let now = now_ms();
            map.retain(|_, e| e.live(now));
        }
    }
}

fn live<'a>(map: &'a Map, key: &str) -> Option<&'a Entry> {
    map.get(key).filter(|e| e.live(now_ms()))
}

#[async_trait::async_trait]
impl CacheDriver for MemoryDriver {
    async fn get(&self, key: &str) -> Result<Option<String>> {
        let mut map = self.lock();
        match map.get(key) {
            Some(e) if e.live(now_ms()) => Ok(Some(e.value.clone())),
            Some(_) => {
                map.remove(key);
                Ok(None)
            }
            None => Ok(None),
        }
    }

    async fn put(&self, key: &str, value: String, ttl: Option<Duration>) -> Result<()> {
        let mut map = self.lock();
        self.insert(&mut map, key, value, expires_at(ttl));
        Ok(())
    }

    async fn add(&self, key: &str, value: String, ttl: Option<Duration>) -> Result<bool> {
        let mut map = self.lock();
        if live(&map, key).is_some() {
            return Ok(false);
        }
        self.insert(&mut map, key, value, expires_at(ttl));
        Ok(true)
    }

    async fn increment(&self, key: &str, by: i64) -> Result<Option<i64>> {
        let mut map = self.lock();
        let Some(e) = live(&map, key) else { return Ok(None) };
        let next = e.value.trim().parse::<i64>().map_err(|_| not_a_number(key))?.saturating_add(by);
        let expires = e.expires;
        map.insert(key.to_string(), Entry { value: next.to_string(), expires });
        Ok(Some(next))
    }

    async fn touch(&self, key: &str, ttl: Duration) -> Result<bool> {
        let mut map = self.lock();
        let now = now_ms();
        match map.get_mut(key) {
            Some(e) if e.live(now) => {
                e.expires = expires_at(Some(ttl));
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    async fn forget(&self, key: &str) -> Result<bool> {
        Ok(self.lock().remove(key).is_some_and(|e| e.live(now_ms())))
    }

    async fn flush(&self) -> Result<()> {
        self.lock().clear();
        Ok(())
    }

    async fn compare_and_swap(&self, key: &str, expected: Option<&str>, value: String, ttl: Option<Duration>) -> Result<bool> {
        let mut map = self.lock();
        if live(&map, key).map(|e| e.value.as_str()) != expected {
            return Ok(false);
        }
        self.insert(&mut map, key, value, expires_at(ttl));
        Ok(true)
    }

    async fn release_lock(&self, name: &str, owner: &str) -> Result<bool> {
        let key = lock_key(name);
        let mut map = self.lock();
        if live(&map, &key).is_some_and(|e| e.value == owner) {
            map.remove(&key);
            return Ok(true);
        }
        Ok(false)
    }

    async fn refresh_lock(&self, name: &str, owner: &str, ttl: Duration) -> Result<bool> {
        let key = lock_key(name);
        let mut map = self.lock();
        let now = now_ms();
        match map.get_mut(&key) {
            Some(e) if e.live(now) && e.value == owner => {
                e.expires = expires_at(Some(ttl));
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    async fn prune(&self) -> Result<()> {
        let now = now_ms();
        self.lock().retain(|_, e| e.live(now));
        Ok(())
    }
}
