//! The process dictionary: `erlang:put/2` and its family.

use super::*;

use rustc_hash::FxHashMap;
use smallvec::SmallVec;

/// Up to this size a search of the entries is faster than the index.
const MAX_SEARCHED: usize = 8;

/// The caller roots the keys and the values.
#[derive(Default)]
pub(crate) struct Dictionary {
    entries: Vec<(u64, u64)>,
    /// The places of the entries by the hash of their keys, once the dictionary
    /// has had more than `MAX_SEARCHED` entries.
    index: Option<FxHashMap<u64, SmallVec<[u32; 4]>>>,
}

/// The collector moves terms, so the hash does not depend on an address. An
/// immediate never changes, and only itself is the same key.
fn hash(ctx: &ProcCtx, key: u64) -> u64 {
    match key & TAG_MASK {
        TAG_CONS | TAG_BOXED => phash2_term(ctx, key) as u64,
        _ => key,
    }
}

impl Dictionary {
    pub(crate) fn entries(&self) -> &[(u64, u64)] {
        &self.entries
    }

    /// The slots of the keys and values, for the collector.
    pub(crate) fn gc_slots(&mut self) -> impl Iterator<Item = &mut u64> {
        self.entries.iter_mut().flat_map(|(k, v)| [k, v])
    }

    fn place(&self, ctx: &ProcCtx, key: u64) -> Option<usize> {
        let is_key = |i: usize| mana_rt_eq_exact(self.entries[i].0, key) == 1;
        match &self.index {
            None => (0..self.entries.len()).find(|&i| is_key(i)),
            Some(index) => {
                let mut places = index.get(&hash(ctx, key))?.iter().map(|&i| i as usize);
                places.find(|&i| is_key(i))
            }
        }
    }

    pub(crate) fn get(&self, ctx: &ProcCtx, key: u64) -> Option<u64> {
        self.place(ctx, key).map(|i| self.entries[i].1)
    }

    /// Returns the old value.
    pub(crate) fn put(&mut self, ctx: &ProcCtx, key: u64, value: u64) -> Option<u64> {
        if let Some(i) = self.place(ctx, key) {
            return Some(std::mem::replace(&mut self.entries[i].1, value));
        }
        self.entries.push((key, value));
        let new = match &mut self.index {
            Some(_) => self.entries.len() - 1,
            None if self.entries.len() > MAX_SEARCHED => 0,
            None => return None,
        };
        let index = self.index.get_or_insert_default();
        for (i, &(key, _)) in self.entries.iter().enumerate().skip(new) {
            index.entry(hash(ctx, key)).or_default().push(i as u32);
        }
        None
    }

    /// Returns the value.
    pub(crate) fn erase(&mut self, ctx: &ProcCtx, key: u64) -> Option<u64> {
        let i = self.place(ctx, key)?;
        let last = self.entries.len() - 1;
        if let Some(index) = &mut self.index {
            let hash_of_key = hash(ctx, key);
            let places = index.get_mut(&hash_of_key).expect("an indexed key");
            places.retain(|&mut place| place as usize != i);
            if places.is_empty() {
                index.remove(&hash_of_key);
            }
            if i != last {
                // The last entry takes the place.
                let moved = index.get_mut(&hash(ctx, self.entries[last].0));
                let mut places = moved.expect("an indexed key").iter_mut();
                let place = places.find(|place| **place as usize == last);
                *place.expect("an indexed key") = i as u32;
            }
        }
        Some(self.entries.swap_remove(i).1)
    }

    pub(crate) fn clear(&mut self) {
        *self = Dictionary::default();
    }
}
