//! The rows of an ets table. The key in the map points into the first row of the
//! key, and only this module changes one without the other.

use std::collections::btree_map::{Entry, OccupiedEntry, VacantEntry};
use std::collections::BTreeMap;
use std::marker::PhantomData;
use std::ops::Bound;

use super::*;

/// A key in a runtime table. With `exact`, 1 and 1.0 are two keys.
///
/// A `Key<'static>` is in a table, and its term belongs to a block that the table
/// owns. Another key borrows the heap like its term.
pub(crate) struct Key<'k> {
    /// An atomic, so that the key of a table can move to another row.
    term: AtomicU64,
    /// Compared before the terms, so that few keys need a comparison of terms. It
    /// is 0 where the order of the keys must be that of the terms.
    hash: u32,
    exact: bool,
    term_borrow: PhantomData<Term<'k>>,
}

impl<'k> Key<'k> {
    /// The key for a table in the order of the keys.
    pub(crate) fn ordered(term: Term<'k>, exact: bool) -> Key<'k> {
        Key {
            term: AtomicU64::new(unsafe { term.raw() }),
            hash: 0,
            exact,
            term_borrow: PhantomData,
        }
    }

    pub(crate) fn hashed(term: Term<'k>) -> Key<'k> {
        Key {
            hash: term.hash(),
            ..Key::ordered(term, true)
        }
    }

    fn word(&self) -> u64 {
        self.term.load(Ordering::Relaxed)
    }

    /// For a comparison with the keys of a map.
    fn to_compare(&self) -> &Key<'static> {
        unsafe { std::mem::transmute::<&Key<'k>, &Key<'static>>(self) }
    }

    /// # Safety
    /// The caller makes the key point into a block that the map owns before it
    /// returns, or drops it.
    pub(crate) unsafe fn into_stored(self) -> Key<'static> {
        unsafe { std::mem::transmute::<Key<'k>, Key<'static>>(self) }
    }
}

impl Key<'static> {
    pub(crate) fn read<'h>(&self, _hold: &'h impl Hold) -> Term<'h> {
        unsafe { Term::from_raw(self.word()) }
    }
}

impl Ord for Key<'_> {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (self.hash.cmp(&other.hash))
            .then_with(|| compare_terms(self.word(), other.word(), self.exact))
    }
}

impl PartialOrd for Key<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Key<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Key<'_> {}

/// The rows of each key, in insertion order. No key has an empty list.
pub(crate) struct Rows {
    map: BTreeMap<Key<'static>, Vec<Block>>,
    len: usize,
    /// The position of the key in a row, from 1 on.
    keypos: usize,
}

impl Rows {
    pub(crate) fn new(keypos: usize) -> Rows {
        Rows {
            map: BTreeMap::new(),
            len: 0,
            keypos,
        }
    }

    /// The number of rows.
    pub(crate) fn len(&self) -> usize {
        self.len
    }

    pub(crate) fn key_count(&self) -> usize {
        self.map.len()
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (&Key<'static>, &[Block])> {
        self.map.iter().map(|(key, same)| (key, same.as_slice()))
    }

    pub(crate) fn contains(&self, key: &Key) -> bool {
        self.map.contains_key(key.to_compare())
    }

    pub(crate) fn get(&self, key: &Key) -> &[Block] {
        self.map.get(key.to_compare()).map_or(&[], Vec::as_slice)
    }

    pub(crate) fn get_key_value(&self, key: &Key) -> Option<(&Key<'static>, &[Block])> {
        let (key, same) = self.map.get_key_value(key.to_compare())?;
        Some((key, same))
    }

    pub(crate) fn forward(
        &self,
        from: Bound<&Key>,
    ) -> impl Iterator<Item = (&Key<'static>, &[Block])> {
        let from = from.map(Key::to_compare);
        let range = self.map.range((from, Bound::Unbounded));
        range.map(|(key, same)| (key, same.as_slice()))
    }

    pub(crate) fn backward(
        &self,
        from: Bound<&Key>,
    ) -> impl Iterator<Item = (&Key<'static>, &[Block])> {
        let from = from.map(Key::to_compare);
        let range = self.map.range((Bound::Unbounded, from)).rev();
        range.map(|(key, same)| (key, same.as_slice()))
    }

    pub(crate) fn take(&mut self, key: &Key) -> Vec<Block> {
        let rows = self.map.remove(key.to_compare()).unwrap_or_default();
        self.len -= rows.len();
        rows
    }

    /// Removes the rows, and returns them.
    pub(crate) fn clear(&mut self) -> Rows {
        let empty = Rows::new(self.keypos);
        std::mem::replace(self, empty)
    }

    /// The place of `key`, to change its rows.
    pub(crate) fn place(&mut self, key: Key) -> Place<'_> {
        let Rows { map, len, keypos } = self;
        let keypos = *keypos;
        // `Free::fill` moves the key into the row, and the map drops the key if it
        // has an equal one.
        match map.entry(unsafe { key.into_stored() }) {
            Entry::Occupied(same) => Place::Taken(Taken { same, len, keypos }),
            Entry::Vacant(place) => Place::Free(Free { place, len, keypos }),
        }
    }
}

/// Makes `key` point into `first`.
fn move_key(key: &Key<'static>, first: &Block, keypos: usize) {
    let fields = tuple_elems(first.term()).expect("a row is a tuple");
    key.term.store(fields[keypos - 1], Ordering::Relaxed);
}

pub(crate) enum Place<'r> {
    Taken(Taken<'r>),
    Free(Free<'r>),
}

/// A key that has rows.
pub(crate) struct Taken<'r> {
    same: OccupiedEntry<'r, Key<'static>, Vec<Block>>,
    len: &'r mut usize,
    keypos: usize,
}

impl Taken<'_> {
    pub(crate) fn key(&self) -> &Key<'static> {
        self.same.key()
    }

    pub(crate) fn rows(&self) -> &[Block] {
        self.same.get()
    }

    /// The key of the row must be equal to that of the place.
    pub(crate) fn push(mut self, row: Block) {
        self.same.get_mut().push(row);
        *self.len += 1;
    }

    /// Replaces row number `i`. The key of the row must be equal to that of the
    /// place.
    pub(crate) fn replace(mut self, i: usize, row: Block) {
        if i == 0 {
            move_key(self.same.key(), &row, self.keypos);
        }
        self.same.get_mut()[i] = row;
    }

    /// Keeps the rows for which `keep` holds. Returns the number of the others. `keep`
    /// must give the same answer for the same row, or the key can point into a row that
    /// is gone.
    pub(crate) fn retain(mut self, keep: impl Fn(&Block) -> bool) -> usize {
        let before = self.same.get().len();
        // The key must not point into a row that is gone.
        match self.same.get().iter().find(|row| keep(row)) {
            Some(first) => move_key(self.same.key(), first, self.keypos),
            None => {
                self.same.remove();
                *self.len -= before;
                return before;
            }
        }
        self.same.get_mut().retain(keep);
        let gone = before - self.same.get().len();
        *self.len -= gone;
        gone
    }
}

/// A key without rows.
pub(crate) struct Free<'r> {
    place: VacantEntry<'r, Key<'static>, Vec<Block>>,
    len: &'r mut usize,
    keypos: usize,
}

impl Free<'_> {
    /// The key of the row must be equal to that of the place.
    pub(crate) fn fill(self, row: Block) {
        move_key(self.place.key(), &row, self.keypos);
        self.place.insert(vec![row]);
        *self.len += 1;
    }
}
