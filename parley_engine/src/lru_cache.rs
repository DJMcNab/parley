// Copyright 2025 the Parley Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use alloc::vec::Vec;

struct Record<T> {
    epoch: u64,
    data: T,
}

pub(crate) struct LruStore<T> {
    entries: Vec<Record<T>>,
    epoch: u64,
    max_entries: usize,
}

impl<T> LruStore<T> {
    pub(crate) fn new(max_entries: usize) -> Self {
        Self {
            entries: Vec::new(),
            epoch: 0,
            max_entries,
        }
    }

    /// Finds the first matching entry, or a slot for insertion on a miss.
    pub(crate) fn entry(&mut self, mut is_match: impl FnMut(&T) -> bool) -> Entry<'_, T> {
        self.epoch += 1;
        let mut oldest_epoch = self.epoch;
        let mut oldest_index = 0;
        for (i, entry) in self.entries.iter().enumerate() {
            if is_match(&entry.data) {
                let entry = &mut self.entries[i];
                entry.epoch = self.epoch;
                return Entry::Occupied(&entry.data);
            }
            if entry.epoch < oldest_epoch {
                oldest_epoch = entry.epoch;
                oldest_index = i;
            }
        }
        Entry::Vacant {
            store: self,
            oldest_index,
        }
    }
}

pub(crate) enum Entry<'a, T> {
    Occupied(&'a T),
    Vacant {
        store: &'a mut LruStore<T>,
        oldest_index: usize,
    },
}

impl<'a, T> Entry<'a, T> {
    pub(crate) fn or_insert_with(self, make: impl FnOnce() -> T) -> &'a T {
        match self {
            Self::Occupied(data) => data,
            Self::Vacant {
                store,
                oldest_index,
            } => {
                let entry = Record {
                    epoch: store.epoch,
                    data: make(),
                };
                if store.entries.len() < store.max_entries {
                    &store.entries.push_mut(entry).data
                } else {
                    store.entries[oldest_index] = entry;
                    &store.entries[oldest_index].data
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::{String, ToString};

    fn entry<'a>(store: &'a mut LruStore<(String, i32)>, key: &str, value: i32) -> &'a i32 {
        &store
            .entry(|(k, _)| k == key)
            .or_insert_with(|| (key.to_string(), value))
            .1
    }

    #[test]
    fn test_retrieve_existing_entry() {
        let mut cache = LruStore::new(3);

        // Insert an entry
        let value1 = entry(&mut cache, "key1", 42);
        assert_eq!(*value1, 42);

        // Retrieve the same entry - make_data should not be called
        let value2 = &cache
            .entry(|(k, _)| k == "key1")
            .or_insert_with(|| panic!("Should not create new data"))
            .1;
        assert_eq!(*value2, 42);
        assert_eq!(cache.entries.len(), 1);
    }

    #[test]
    fn test_multiple_entries() {
        let mut cache = LruStore::new(3);

        assert_eq!(*entry(&mut cache, "key1", 1), 1);
        assert_eq!(*entry(&mut cache, "key2", 2), 2);
        assert_eq!(*entry(&mut cache, "key3", 3), 3);

        assert_eq!(cache.entries.len(), 3);
        assert_eq!(cache.epoch, 3);
    }

    #[test]
    fn test_lru_eviction() {
        let mut cache = LruStore::new(3);

        // Add three entries
        entry(&mut cache, "key1", 1);
        entry(&mut cache, "key2", 2);
        entry(&mut cache, "key3", 3);

        // Access key1 to update its epoch
        cache
            .entry(|(k, _)| k == "key1")
            .or_insert_with(|| panic!("Should not create"));

        // Add key4 - should evict key2 (oldest untouched)
        entry(&mut cache, "key4", 4);

        // Verify key1 is still present
        let value1 = &cache
            .entry(|(k, _)| k == "key1")
            .or_insert_with(|| panic!("key1 should still be present"))
            .1;
        assert_eq!(*value1, 1);

        // Verify key2 was evicted
        let mut was_created = false;
        cache.entry(|(k, _)| k == "key2").or_insert_with(|| {
            was_created = true;
            ("key2".to_string(), 20)
        });
        assert!(was_created, "key2 should have been evicted");
    }

    #[test]
    fn test_lru_eviction_after_multiple_hits() {
        let mut cache = LruStore::new(3);

        entry(&mut cache, "key1", 1);
        entry(&mut cache, "key2", 2);
        entry(&mut cache, "key3", 3);

        // Hit all three in order: key3 first (making it LRU among hits),
        // then key1, then key2 (most recently used).
        cache
            .entry(|(k, _)| k == "key3")
            .or_insert_with(|| panic!("Should not create"));
        cache
            .entry(|(k, _)| k == "key1")
            .or_insert_with(|| panic!("Should not create"));
        cache
            .entry(|(k, _)| k == "key2")
            .or_insert_with(|| panic!("Should not create"));

        // Insert key4 — should evict key3 (least recently accessed)
        entry(&mut cache, "key4", 4);

        // key1 and key2 should still be present with original values
        let v1 = &cache
            .entry(|(k, _)| k == "key1")
            .or_insert_with(|| panic!("key1 should still be present"))
            .1;
        assert_eq!(*v1, 1);

        let v2 = &cache
            .entry(|(k, _)| k == "key2")
            .or_insert_with(|| panic!("key2 should still be present"))
            .1;
        assert_eq!(*v2, 2);

        // key3 should have been evicted
        let mut key3_recreated = false;
        cache.entry(|(k, _)| k == "key3").or_insert_with(|| {
            key3_recreated = true;
            ("key3".to_string(), 30)
        });
        assert!(key3_recreated, "key3 should have been evicted as the LRU");
    }
}
