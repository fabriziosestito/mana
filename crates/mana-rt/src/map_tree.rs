//! The form of a map with more than `MAP_FLAT_MAX` keys: a tree with 16 slots in
//! each node, where the hash of a key gives its slot at each depth.
//!
//! A slot holds a pair, or a child node for two keys or more. So the keys alone
//! give the shape: equal maps have equal nodes. Keys with the same hash are at
//! the depth `DEPTHS`, in a flat map of any size, which is no term by itself.
//!
//! The functions with `out` write to memory that the caller has allocated. They
//! take terms that no collection has moved since.

use super::*;
use std::cmp::Ordering;

/// A hash has this many slots of 4 bits.
const DEPTHS: usize = 16;

/// The hash of a key, with the slot of the root in the highest bits. BEAM takes
/// it from the lowest ones.
pub(crate) fn key_place(key: u64) -> u64 {
    let hash = internal_hash(key);
    #[cfg(test)]
    let hash = tests::weaken(hash);
    reverse_slots(hash)
}

fn reverse_slots(x: u64) -> u64 {
    const LOW: u64 = 0x0F0F_0F0F_0F0F_0F0F;
    let x = x.swap_bytes();
    (x & LOW) << 4 | x >> 4 & LOW
}

#[inline]
fn slot_bit(place: u64, depth: usize) -> u32 {
    1 << (place >> (60 - 4 * depth) & 15)
}

/// The depths at which two keys have the same slot, from the root on.
fn shared_depths(a: u64, b: u64) -> usize {
    (a ^ b).leading_zeros() as usize / 4
}

#[inline]
fn same_key(a: u64, b: u64) -> bool {
    a == b || mana_rt_eq_exact(a, b) == 1
}

/// The words after the header of a node, and after the size in a root.
#[inline]
pub(crate) fn node_words(header: u64) -> usize {
    let (pairs, children) = (header >> 8 & 0xffff, header >> 24);
    (2 * pairs.count_ones() + children.count_ones()) as usize
}

/// The position of the slot among those in `bits`.
#[inline]
fn rank(bits: u32, bit: u32) -> usize {
    (bits & (bit - 1)).count_ones() as usize
}

fn size_word(n: usize) -> u64 {
    (n as u64) << 3 | TAG_SMALL
}

/// `[header | keys | values | children]`, with the size after the header of a
/// root.
#[derive(Clone, Copy)]
struct Node {
    header: u64,
    words: *const u64,
}

impl Node {
    #[inline]
    unsafe fn at(p: *const u64) -> Node {
        let header = unsafe { *p };
        let first = if header & 0xff == KIND_MAP_TREE { 2 } else { 1 };
        Node {
            header,
            words: unsafe { p.add(first) },
        }
    }

    fn header(kind: u64, pairs: u32, children: u32) -> u64 {
        kind | (pairs as u64) << 8 | (children as u64) << 24
    }

    /// The slots that hold a pair.
    #[inline]
    fn pairs(&self) -> u32 {
        (self.header >> 8 & 0xffff) as u32
    }

    /// The slots that hold a node.
    #[inline]
    fn children(&self) -> u32 {
        (self.header >> 24) as u32
    }

    fn pair_count(&self) -> usize {
        self.pairs().count_ones() as usize
    }

    #[inline]
    unsafe fn key(&self, i: usize) -> u64 {
        unsafe { *self.words.add(i) }
    }

    #[inline]
    unsafe fn value(&self, i: usize) -> *const u64 {
        unsafe { self.words.add(self.pair_count() + i) }
    }

    #[inline]
    unsafe fn child(&self, bit: u32) -> *const u64 {
        let i = 2 * self.pair_count() + rank(self.children(), bit);
        unsafe { *self.words.add(i) as *const u64 }
    }

    unsafe fn pair_at(&self, bit: u32) -> (u64, u64) {
        let i = rank(self.pairs(), bit);
        unsafe { (self.key(i), *self.value(i)) }
    }
}

pub(crate) unsafe fn tree_size(tree: *const u64) -> usize {
    unsafe { (*tree.add(1) >> 3) as usize }
}

/// The place of the value.
pub(crate) unsafe fn tree_find(tree: *const u64, key: u64) -> Option<*const u64> {
    let place = key_place(key);
    let mut p = tree;
    unsafe {
        for depth in 0..DEPTHS {
            let node = Node::at(p);
            let bit = slot_bit(place, depth);
            if node.pairs() & bit != 0 {
                let i = rank(node.pairs(), bit);
                return same_key(node.key(i), key).then(|| node.value(i));
            }
            if node.children() & bit == 0 {
                return None;
            }
            p = node.child(bit);
        }
        let (p, n) = flat_parts(p as u64)?;
        let i = map_index(p, n, key).ok()?;
        Some(p.add(1 + n + i))
    }
}

/// The free part of an allocation.
struct Out(*mut u64);

impl Out {
    unsafe fn take(&mut self, words: usize) -> *mut u64 {
        let p = self.0;
        self.0 = unsafe { p.add(words) };
        p
    }
}

#[derive(Clone, Copy)]
enum Edit {
    Keep,
    Insert(usize, u64),
    Remove(usize),
}

/// Copies `n` words with one edit. Returns the end of the copy.
unsafe fn copy_edited(from: *const u64, n: usize, to: *mut u64, edit: Edit) -> *mut u64 {
    use std::ptr::copy_nonoverlapping as copy;
    unsafe {
        match edit {
            Edit::Keep => {
                copy(from, to, n);
                to.add(n)
            }
            Edit::Insert(i, word) => {
                copy(from, to, i);
                *to.add(i) = word;
                copy(from.add(i), to.add(i + 1), n - i);
                to.add(n + 1)
            }
            Edit::Remove(i) => {
                copy(from, to, i);
                copy(from.add(i + 1), to.add(i), n - i - 1);
                to.add(n - 1)
            }
        }
    }
}

/// What a copy of a node has instead of the old content of one slot.
#[derive(Clone, Copy)]
enum Slot {
    Empty,
    Pair(u64, u64),
    Child(u64),
}

impl Slot {
    fn words(self) -> usize {
        match self {
            Slot::Empty => 0,
            Slot::Pair(..) => 2,
            Slot::Child(_) => 1,
        }
    }
}

/// Copies the node at `p` with another content of the slot `bit`.
unsafe fn copy_node(p: *const u64, bit: u32, new: Slot, out: &mut Out) -> *mut u64 {
    unsafe {
        let node = Node::at(p);
        let (pairs, children) = (node.pairs() & !bit, node.children() & !bit);
        let (new_pairs, new_children) = match new {
            Slot::Empty => (pairs, children),
            Slot::Pair(..) => (pairs | bit, children),
            Slot::Child(_) => (pairs, children | bit),
        };
        let kind = node.header & 0xff;
        let header = Node::header(kind, new_pairs, new_children);
        let to = out.take(1 + payload_words(header));
        *to = header;
        let mut at = to.add(1);
        if kind == KIND_MAP_TREE {
            *at = *p.add(1);
            at = at.add(1);
        }
        let edit = |old: u32, now: u32, word: u64| {
            let i = rank(old, bit);
            match (old & bit != 0, now & bit != 0) {
                (false, true) => Edit::Insert(i, word),
                (true, false) => Edit::Remove(i),
                _ => Edit::Keep,
            }
        };
        let (key, value, child) = match new {
            Slot::Empty => (0, 0, 0),
            Slot::Pair(k, v) => (k, v, 0),
            Slot::Child(c) => (0, 0, c),
        };
        let n = node.pair_count();
        let values = node.words.add(n);
        at = copy_edited(node.words, n, at, edit(node.pairs(), new_pairs, key));
        let new_values = at;
        at = copy_edited(values, n, at, edit(node.pairs(), new_pairs, value));
        let n_children = node.children().count_ones() as usize;
        copy_edited(
            values.add(n),
            n_children,
            at,
            edit(node.children(), new_children, child),
        );
        if let Slot::Pair(_, v) = new {
            // An edit that keeps the pair has not written it.
            *new_values.add(rank(new_pairs, bit)) = v;
        }
        to
    }
}

/// Copies the nodes above `depth` on the path to `place`. The caller writes the
/// node at `depth` next. Returns the old one.
unsafe fn copy_path(tree: *const u64, place: u64, depth: usize, out: &mut Out) -> *const u64 {
    let mut p = tree;
    unsafe {
        for d in 0..depth {
            let node = Node::at(p);
            let words = 1 + payload_words(node.header);
            let to = out.take(words);
            std::ptr::copy_nonoverlapping(p, to, words);
            let bit = slot_bit(place, d);
            let first = node.words.offset_from(p) as usize;
            let child = first + 2 * node.pair_count() + rank(node.children(), bit);
            *to.add(child) = out.0 as u64;
            p = node.child(bit);
        }
    }
    p
}

/// Writes a flat map from pairs in the order of their keys.
unsafe fn write_flat(pairs: &[(u64, u64)], out: &mut Out) -> *mut u64 {
    let n = pairs.len();
    unsafe {
        let p = out.take(1 + 2 * n);
        *p = (n as u64) << 8 | KIND_MAP;
        for (i, &(k, v)) in pairs.iter().enumerate() {
            *p.add(1 + i) = k;
            *p.add(1 + n + i) = v;
        }
        p
    }
}

/// How an update changes the nodes on the path to its key.
enum Update {
    /// Another value, in a node or in a flat map of keys with one hash.
    Replace,
    /// A pair in an empty slot.
    Insert,
    /// The slot holds the pair of another key, with this place.
    Split(u64),
    /// Another key with the same hash as those in the flat map.
    Collide,
}

/// An update of one key. It has the size of the new nodes before they exist.
pub(crate) struct Put {
    place: u64,
    /// The depth of the node that changes.
    depth: usize,
    update: Update,
    pub(crate) words: usize,
}

impl Put {
    pub(crate) fn replaces(&self) -> bool {
        matches!(self.update, Update::Replace)
    }

    /// `None` if the key has this value already.
    pub(crate) unsafe fn plan(tree: *const u64, key: u64, value: u64) -> Option<Put> {
        let place = key_place(key);
        let mut p = tree;
        let mut words = 0;
        let mut depth = 0;
        let (update, added) = unsafe {
            loop {
                words += 1 + payload_words(*p);
                if depth == DEPTHS {
                    let (p, n) = flat_parts(p as u64).expect("keys with one hash");
                    break match map_index(p, n, key) {
                        Ok(i) if *p.add(1 + n + i) == value => return None,
                        Ok(_) => (Update::Replace, 0),
                        Err(_) => (Update::Collide, 2),
                    };
                }
                let node = Node::at(p);
                let bit = slot_bit(place, depth);
                if node.pairs() & bit != 0 {
                    let (k, v) = node.pair_at(bit);
                    if same_key(k, key) {
                        if v == value {
                            return None;
                        }
                        break (Update::Replace, 0);
                    }
                    let other = key_place(k);
                    let below = shared_depths(place, other) - depth - 1;
                    // The pair becomes a child. Nodes with one child follow, and
                    // then one with two pairs.
                    break (Update::Split(other), 2 * below + 5 - 1);
                }
                if node.children() & bit == 0 {
                    break (Update::Insert, 2);
                }
                p = node.child(bit);
                depth += 1;
            }
        };
        Some(Put {
            place,
            depth,
            update,
            words: words + added,
        })
    }

    /// Writes the new tree to `to`, which has `words` words.
    pub(crate) unsafe fn write(&self, tree: *const u64, key: u64, value: u64, to: *mut u64) -> u64 {
        let out = &mut Out(to);
        unsafe {
            let p = copy_path(tree, self.place, self.depth, out);
            if self.depth == DEPTHS {
                let (p, n) = flat_parts(p as u64).expect("keys with one hash");
                write_flat_put(p, n, key, value, out);
            } else {
                let bit = slot_bit(self.place, self.depth);
                let Update::Split(other) = self.update else {
                    copy_node(p, bit, Slot::Pair(key, value), out);
                    return self.finish(tree, to);
                };
                let old = Node::at(p).pair_at(bit);
                let words = payload_words(*p) + 1 - 2 + Slot::Child(0).words();
                let child = out.0.add(words) as u64;
                copy_node(p, bit, Slot::Child(child), out);
                write_two(old, other, (key, value), self.place, self.depth + 1, out);
            }
            self.finish(tree, to)
        }
    }

    unsafe fn finish(&self, tree: *const u64, to: *mut u64) -> u64 {
        unsafe { *to.add(1) = size_word(tree_size(tree) + !self.replaces() as usize) };
        to as u64
    }
}

unsafe fn write_flat_put(p: *const u64, n: usize, key: u64, value: u64, out: &mut Out) {
    unsafe {
        let (at, edit, edit_value) = match map_index(p, n, key) {
            Ok(i) => (i, Edit::Keep, Edit::Keep),
            Err(i) => (i, Edit::Insert(i, key), Edit::Insert(i, value)),
        };
        let count = n + matches!(edit, Edit::Insert(..)) as usize;
        let to = out.take(1 + 2 * count);
        *to = (count as u64) << 8 | KIND_MAP;
        let values = copy_edited(p.add(1), n, to.add(1), edit);
        copy_edited(p.add(1 + n), n, values, edit_value);
        *values.add(at) = value;
    }
}

/// Writes the nodes from `depth` on that hold two keys.
unsafe fn write_two(
    a: (u64, u64),
    place_a: u64,
    b: (u64, u64),
    place_b: u64,
    depth: usize,
    out: &mut Out,
) {
    unsafe {
        let last = shared_depths(place_a, place_b);
        for d in depth..last {
            let p = out.take(2);
            *p = Node::header(KIND_MAP_NODE, 0, slot_bit(place_a, d));
            *p.add(1) = out.0 as u64;
        }
        if last == DEPTHS {
            let a_first = map_key_cmp(a.0, b.0).is_lt();
            write_flat(&if a_first { [a, b] } else { [b, a] }, out);
            return;
        }
        let (x, y) = if place_a < place_b { (a, b) } else { (b, a) };
        let p = out.take(5);
        let pairs = slot_bit(place_a, last) | slot_bit(place_b, last);
        *p = Node::header(KIND_MAP_NODE, pairs, 0);
        for (i, word) in [x.0, y.0, x.1, y.1].into_iter().enumerate() {
            *p.add(1 + i) = word;
        }
    }
}

/// The removal of one key from a tree that stays a tree.
pub(crate) struct Removal {
    place: u64,
    /// The depth of the node that loses a slot or gets a pair for a child.
    depth: usize,
    /// The depth of the node that held the key. If it is larger than `depth`, one
    /// pair was left there, and it moves up.
    from: usize,
    pub(crate) words: usize,
}

impl Removal {
    /// `None` if the map does not have the key.
    pub(crate) unsafe fn plan(tree: *const u64, key: u64) -> Option<Removal> {
        let place = key_place(key);
        let mut p = tree;
        // The words of the nodes up to each depth.
        let mut sums = [0; DEPTHS + 1];
        // The lowest depth such that the nodes below have only one child.
        let mut lone_from = 0;
        let mut from = 0;
        unsafe {
            let left = loop {
                let before = if from == 0 { 0 } else { sums[from - 1] };
                sums[from] = before + 1 + payload_words(*p);
                if from == DEPTHS {
                    let (p, n) = flat_parts(p as u64)?;
                    map_index(p, n, key).ok()?;
                    break n - 1;
                }
                let node = Node::at(p);
                let bit = slot_bit(place, from);
                if node.pairs() & bit != 0 {
                    if !same_key(node.pair_at(bit).0, key) {
                        return None;
                    }
                    let children = node.children().count_ones() as usize;
                    // A child holds two keys at least.
                    break node.pair_count() - 1 + 2 * children;
                }
                if node.children() & bit == 0 {
                    return None;
                }
                if from == 0 || node.pairs() != 0 || node.children() != bit {
                    lone_from = from;
                }
                p = node.child(bit);
                from += 1;
            };
            // A child becomes a pair, or a pair goes.
            let (depth, words) = if left == 1 && from > 0 {
                (lone_from, sums[lone_from] + 1)
            } else {
                (from, sums[from] - 2)
            };
            Some(Removal {
                place,
                depth,
                from,
                words,
            })
        }
    }

    pub(crate) unsafe fn write(&self, tree: *const u64, key: u64, to: *mut u64) -> u64 {
        let out = &mut Out(to);
        unsafe {
            let p = copy_path(tree, self.place, self.depth, out);
            if self.depth == DEPTHS {
                let (p, n) = flat_parts(p as u64).expect("keys with one hash");
                let i = map_index(p, n, key).expect("the key");
                let to = out.take(1 + 2 * (n - 1));
                *to = (n as u64 - 1) << 8 | KIND_MAP;
                let values = copy_edited(p.add(1), n, to.add(1), Edit::Remove(i));
                copy_edited(p.add(1 + n), n, values, Edit::Remove(i));
            } else {
                let slot = if self.from > self.depth {
                    let (k, v) = self.survivor(p, key);
                    Slot::Pair(k, v)
                } else {
                    Slot::Empty
                };
                copy_node(p, slot_bit(self.place, self.depth), slot, out);
            }
            *to.add(1) = size_word(tree_size(tree) - 1);
        }
        to as u64
    }

    /// The pair that is left where `key` was.
    unsafe fn survivor(&self, p: *const u64, key: u64) -> (u64, u64) {
        let mut p = p;
        unsafe {
            for depth in self.depth..self.from {
                p = Node::at(p).child(slot_bit(self.place, depth));
            }
            if self.from == DEPTHS {
                let (p, n) = flat_parts(p as u64).expect("keys with one hash");
                let i = 1 - map_index(p, n, key).expect("the key");
                return (*p.add(1 + i), *p.add(1 + n + i));
            }
            let node = Node::at(p);
            let i = 1 - rank(node.pairs(), slot_bit(self.place, self.from));
            (node.key(i), *node.value(i))
        }
    }
}

#[derive(Clone, Copy)]
struct Entry {
    place: u64,
    /// The index in the list of the keys.
    at: usize,
}

/// A map from a list of keys, where the last one of equal keys wins.
pub(crate) struct Build {
    /// Without duplicates, in the order of the slots. Keys with the same hash are
    /// in the order of the keys.
    entries: Vec<Entry>,
    pub(crate) words: usize,
}

impl Build {
    pub(crate) fn plan(keys: impl Iterator<Item = u64> + Clone) -> Build {
        let mut entries: Vec<Entry> = (keys.clone().enumerate())
            .map(|(at, key)| Entry {
                place: key_place(key),
                at,
            })
            .collect();
        entries.sort_unstable_by_key(|e| (e.place, e.at));
        if entries.windows(2).any(|w| w[0].place == w[1].place) {
            entries = without_duplicates(entries, &keys.collect::<Vec<_>>());
        }
        let n = entries.len();
        let words = if n <= MAP_FLAT_MAX {
            1 + 2 * n
        } else {
            // A node starts at each depth that an entry shares with the next one
            // but not with the one before it. It has a header, and a word in its
            // parent.
            let mut nodes = 0;
            let mut open = 0;
            for w in entries.windows(2) {
                let shared = shared_depths(w[0].place, w[1].place);
                nodes += shared.saturating_sub(open);
                open = shared;
            }
            2 + 2 * n + 2 * nodes
        };
        Build { entries, words }
    }

    /// Writes the map to `to`, which has `words` words. `pair` gives the pair of a
    /// key by its index in the list.
    pub(crate) unsafe fn write(&self, pair: impl Fn(usize) -> (u64, u64), to: *mut u64) -> u64 {
        let n = self.entries.len();
        let out = &mut Out(to);
        unsafe {
            if n <= MAP_FLAT_MAX {
                let mut pairs: smallvec::SmallVec<[(u64, u64); MAP_FLAT_MAX]> =
                    self.entries.iter().map(|e| pair(e.at)).collect();
                pairs.sort_unstable_by(|a, b| map_key_cmp(a.0, b.0));
                write_flat(&pairs, out);
            } else {
                write_entries(&self.entries, 0, &pair, out);
                *to.add(1) = size_word(n);
            }
        }
        to as u64
    }
}

fn without_duplicates(mut entries: Vec<Entry>, keys: &[u64]) -> Vec<Entry> {
    for same in entries.chunk_by_mut(|a, b| a.place == b.place) {
        if same.len() > 1 {
            same.sort_unstable_by(|a, b| map_key_cmp(keys[a.at], keys[b.at]).then(b.at.cmp(&a.at)));
        }
    }
    // The last of equal keys is the first one now.
    entries.dedup_by(|b, a| a.place == b.place && same_key(keys[a.at], keys[b.at]));
    entries
}

/// Writes the node at `depth` that holds the entries.
unsafe fn write_entries(
    entries: &[Entry],
    depth: usize,
    pair: &impl Fn(usize) -> (u64, u64),
    out: &mut Out,
) -> u64 {
    unsafe {
        if depth == DEPTHS {
            let pairs: Vec<_> = entries.iter().map(|e| pair(e.at)).collect();
            return write_flat(&pairs, out) as u64;
        }
        let (mut pairs, mut children) = (0, 0);
        let mut starts = [0; 17];
        let mut slots = 0;
        let mut start = 0;
        while start < entries.len() {
            let bit = slot_bit(entries[start].place, depth);
            let same = entries[start..]
                .iter()
                .take_while(|e| slot_bit(e.place, depth) == bit)
                .count();
            if same == 1 {
                pairs |= bit;
            } else {
                children |= bit;
            }
            starts[slots] = start;
            slots += 1;
            start += same;
        }
        starts[slots] = start;
        let kind = if depth == 0 {
            KIND_MAP_TREE
        } else {
            KIND_MAP_NODE
        };
        let header = Node::header(kind, pairs, children);
        let p = out.take(1 + payload_words(header));
        *p = header;
        let keys = p.add(if depth == 0 { 2 } else { 1 });
        let n = pairs.count_ones() as usize;
        let (mut i, mut child) = (0, keys.add(2 * n));
        for range in starts[..=slots].windows(2) {
            let inside = &entries[range[0]..range[1]];
            if let [one] = inside {
                (*keys.add(i), *keys.add(n + i)) = pair(one.at);
                i += 1;
            } else {
                *child = write_entries(inside, depth + 1, pair, out);
                child = child.add(1);
            }
        }
        p as u64
    }
}

/// The content of a slot. Two trees can hold the same keys at different depths,
/// so a pair can stand for the node that it would be in.
#[derive(Clone, Copy)]
enum Item {
    Pair {
        key: u64,
        value: u64,
        /// The place, once it is known.
        place: Option<u64>,
    },
    Node(*const u64),
}

impl Item {
    /// Finds out the place of a pair.
    fn place(&mut self, find: impl FnOnce(u64) -> u64) {
        if let Item::Pair { key, place, .. } = self {
            if place.is_none() {
                *place = Some(find(*key));
            }
        }
    }

    /// The slots of the node at `depth` with a pair, and those with a child.
    unsafe fn slots(&self, depth: usize) -> (u32, u32) {
        match *self {
            Item::Pair { place, .. } => (slot_bit(place.expect("the place"), depth), 0),
            Item::Node(p) => {
                let node = unsafe { Node::at(p) };
                (node.pairs(), node.children())
            }
        }
    }

    /// The content of one of the slots.
    unsafe fn slot(&self, bit: u32) -> Item {
        match *self {
            Item::Pair { .. } => *self,
            Item::Node(p) => unsafe {
                let node = Node::at(p);
                if node.children() & bit != 0 {
                    return Item::Node(node.child(bit));
                }
                let (key, value) = node.pair_at(bit);
                Item::Pair {
                    key,
                    value,
                    place: None,
                }
            },
        }
    }

    /// The pairs at the depth `DEPTHS`, in the order of the keys.
    unsafe fn same_hash(&self) -> Vec<(u64, u64)> {
        match *self {
            Item::Pair { key, value, .. } => vec![(key, value)],
            Item::Node(p) => unsafe { Entries::of_node(p).collect() },
        }
    }

    unsafe fn keys(&self) -> impl Iterator<Item = u64> {
        let (pair, entries) = match *self {
            Item::Pair { key, .. } => (Some(key), None),
            Item::Node(p) => (None, Some(unsafe { Entries::of_node(p) })),
        };
        pair.into_iter()
            .chain(entries.into_iter().flatten().map(|(k, _)| k))
    }
}

/// Reads the slots of an item from the lowest on.
struct Reader {
    item: Item,
    pairs: u32,
    pair_count: usize,
    key: *const u64,
    child: *const u64,
}

impl Reader {
    unsafe fn new(item: Item) -> Reader {
        let mut reader = Reader {
            item,
            pairs: 0,
            pair_count: 0,
            key: std::ptr::null(),
            child: std::ptr::null(),
        };
        if let Item::Node(p) = item {
            let node = unsafe { Node::at(p) };
            reader.pairs = node.pairs();
            reader.pair_count = node.pair_count();
            reader.key = node.words;
            reader.child = unsafe { node.words.add(2 * reader.pair_count) };
        }
        reader
    }

    /// The content of the slot `bit`, which is the next one in use.
    #[inline]
    unsafe fn next(&mut self, bit: u32) -> Item {
        unsafe {
            if let Item::Pair { .. } = self.item {
                return self.item;
            }
            if self.pairs & bit != 0 {
                let (key, value) = (*self.key, *self.key.add(self.pair_count));
                self.key = self.key.add(1);
                return Item::Pair {
                    key,
                    value,
                    place: None,
                };
            }
            let child = *self.child as *const u64;
            self.child = self.child.add(1);
            Item::Node(child)
        }
    }
}

/// The slots in `bits`, from the lowest on.
fn each_bit(mut bits: u32) -> impl Iterator<Item = u32> {
    std::iter::from_fn(move || {
        let bit = bits & bits.wrapping_neg();
        bits &= !bit;
        (bit != 0).then_some(bit)
    })
}

/// The union of two trees. The pairs of `b` win.
pub(crate) struct Merge {
    /// What the walk decided and the places that it needed, in the order of the
    /// walk. So the second walk neither hashes nor compares.
    notes: Vec<u64>,
    /// The keys in both trees.
    common: usize,
    pub(crate) words: usize,
}

/// The note for a part of the result that is the part of `b`.
const TAKE_B: u64 = 0;

impl Merge {
    /// `None` if the result is `b`.
    pub(crate) unsafe fn plan(a: *const u64, b: *const u64) -> Option<Merge> {
        let mut merge = Merge {
            notes: Vec::new(),
            common: 0,
            words: 1,
        };
        let changed = unsafe { merge.measure(Item::Node(a), Item::Node(b), 0) };
        changed.then_some(merge)
    }

    /// Whether the result for these two differs from `b`. If it does, it is a new
    /// node at `depth`.
    unsafe fn measure(&mut self, mut a: Item, mut b: Item, depth: usize) -> bool {
        let note = self.notes.len();
        self.notes.push(TAKE_B);
        unsafe {
            match (a, b) {
                (Item::Node(p), Item::Node(q)) if p == q => {
                    self.common += a.keys().count();
                    return false;
                }
                (Item::Pair { key: k, .. }, Item::Pair { key: l, .. }) if same_key(k, l) => {
                    self.common += 1;
                    return false;
                }
                _ => {}
            }
            if depth == DEPTHS {
                let (a, b) = (a.same_hash(), b.same_hash());
                let count = merge_sorted(&a, &b).len();
                self.common += a.len() + b.len() - count;
                if count == b.len() {
                    return false;
                }
                self.notes[note] = count as u64;
                self.words += 1 + 2 * count;
                return true;
            }
            for item in [&mut a, &mut b] {
                item.place(|key| {
                    let place = key_place(key);
                    self.notes.push(place);
                    place
                });
            }
            let ((a_pairs, a_children), (b_pairs, b_children)) = (a.slots(depth), b.slots(depth));
            let (in_a, in_b) = (a_pairs | a_children, b_pairs | b_children);
            let (mut pairs, mut children) = (a_pairs & !in_b | b_pairs, a_children | b_children);
            let mut changed = in_a & !in_b != 0;
            for bit in each_bit(in_a & in_b) {
                if self.measure(a.slot(bit), b.slot(bit), depth + 1) {
                    pairs &= !bit;
                    children |= bit;
                    changed = true;
                }
            }
            if !changed {
                // Nothing below is new, so it has no words.
                self.notes.truncate(note + 1);
                return false;
            }
            let header = Node::header(KIND_MAP_NODE, pairs, children);
            self.notes[note] = header;
            self.words += 1 + payload_words(header);
            true
        }
    }

    pub(crate) unsafe fn write(&self, a: *const u64, b: *const u64, to: *mut u64) -> u64 {
        let mut notes = self.notes.iter().copied();
        unsafe {
            self.write_item(Item::Node(a), Item::Node(b), 0, &mut notes, &mut Out(to));
            *to.add(1) = size_word(tree_size(a) + tree_size(b) - self.common);
        }
        to as u64
    }

    unsafe fn write_item(
        &self,
        mut a: Item,
        mut b: Item,
        depth: usize,
        notes: &mut impl Iterator<Item = u64>,
        out: &mut Out,
    ) -> Item {
        let note = notes.next().expect("a note");
        if note == TAKE_B {
            return b;
        }
        unsafe {
            if depth == DEPTHS {
                let merged = merge_sorted(&a.same_hash(), &b.same_hash());
                return Item::Node(write_flat(&merged, out));
            }
            for item in [&mut a, &mut b] {
                item.place(|_| notes.next().expect("a place"));
            }
            let kind = if depth == 0 {
                KIND_MAP_TREE
            } else {
                KIND_MAP_NODE
            };
            let header = note & !0xff | kind;
            let p = out.take(1 + payload_words(header));
            *p = header;
            let node = Node::at(p);
            let n = node.pair_count();
            let words = node.words.cast_mut();
            let (mut i, mut child) = (0, 2 * n);
            let slots = |item: &Item| {
                let (pairs, children) = item.slots(depth);
                pairs | children
            };
            let (in_a, in_b) = (slots(&a), slots(&b));
            let (mut a, mut b) = (Reader::new(a), Reader::new(b));
            for bit in each_bit(in_a | in_b) {
                let item = if in_b & bit == 0 {
                    a.next(bit)
                } else if in_a & bit == 0 {
                    b.next(bit)
                } else {
                    self.write_item(a.next(bit), b.next(bit), depth + 1, notes, out)
                };
                match item {
                    Item::Pair { key, value, .. } => {
                        *words.add(i) = key;
                        *words.add(n + i) = value;
                        i += 1;
                    }
                    Item::Node(q) => {
                        *words.add(child) = q as u64;
                        child += 1;
                    }
                }
            }
            Item::Node(p)
        }
    }
}

/// The union of pairs in the order of the keys. Those of `b` win.
fn merge_sorted(a: &[(u64, u64)], b: &[(u64, u64)]) -> Vec<(u64, u64)> {
    let mut out = Vec::with_capacity(a.len() + b.len());
    let (mut a, mut b) = (a.iter().peekable(), b.iter().peekable());
    while let (Some(x), Some(y)) = (a.peek(), b.peek()) {
        let order = map_key_cmp(x.0, y.0);
        if order.is_le() {
            let x = a.next().unwrap();
            if order.is_lt() {
                out.push(*x);
            }
        } else {
            out.push(*b.next().unwrap());
        }
    }
    out.extend(a.chain(b));
    out
}

/// What decides the order of two trees of the same size.
#[derive(Default)]
pub(crate) struct Difference {
    /// The smallest key that only the first one has, and that only the second one
    /// has.
    only: [Option<u64>; 2],
    /// The order of two keys that were compared on the way. Keys can hold maps with
    /// such keys, so a second comparison would double the time at each level.
    compared: Option<([Option<u64>; 2], Ordering)>,
    /// The keys with two values that are not the same word.
    values: Vec<(u64, u64, u64)>,
}

/// The index of the word after the last key of a node.
pub(crate) unsafe fn first_value(p: *const u64) -> usize {
    unsafe {
        let node = Node::at(p);
        node.words.add(node.pair_count()).offset_from(p) as usize
    }
}

impl Difference {
    pub(crate) unsafe fn of(a: *const u64, b: *const u64) -> Difference {
        let mut found = Difference::default();
        unsafe { found.walk(Item::Node(a), Item::Node(b), 0) };
        found.values.sort_unstable_by(|x, y| map_key_cmp(x.0, y.0));
        found
    }

    /// The order of the keys. Two maps with the same keys are equal here.
    pub(crate) fn key_order(&self) -> Ordering {
        match (self.only, self.compared) {
            (only, Some((keys, order))) if only == keys => order,
            ([Some(a), Some(b)], _) => map_key_cmp(a, b),
            _ => Ordering::Equal,
        }
    }

    /// The values that differ, in the order of their keys.
    pub(crate) fn values(&self) -> (Box<[u64]>, Box<[u64]>) {
        let side = |f: fn(&(u64, u64, u64)) -> u64| self.values.iter().map(f).collect();
        (side(|v| v.1), side(|v| v.2))
    }

    fn only_in(&mut self, side: usize, key: u64) {
        let least = &mut self.only[side];
        if least.is_none_or(|old| map_key_cmp(key, old).is_lt()) {
            *least = Some(key);
        }
    }

    /// Compares pairs in the order of their keys.
    fn pairs(&mut self, a: &[(u64, u64)], b: &[(u64, u64)]) {
        let (mut i, mut j) = (0, 0);
        let mut first = None;
        while i < a.len() || j < b.len() {
            let order = match (a.get(i), b.get(j)) {
                (Some(x), Some(y)) => map_key_cmp(x.0, y.0),
                (Some(_), None) => Ordering::Less,
                _ => Ordering::Greater,
            };
            match order {
                Ordering::Less => self.only_in(0, a[i].0),
                Ordering::Greater => self.only_in(1, b[j].0),
                Ordering::Equal if a[i].1 != b[j].1 => {
                    self.values.push((a[i].0, a[i].1, b[j].1));
                }
                Ordering::Equal => {}
            }
            if let (Some(x), Some(y)) = (a.get(i), b.get(j)) {
                first = first.or(order.is_ne().then_some(([Some(x.0), Some(y.0)], order)));
            }
            i += order.is_le() as usize;
            j += order.is_ge() as usize;
        }
        if first.is_some_and(|(keys, _)| keys == self.only) {
            self.compared = first;
        }
    }

    unsafe fn walk(&mut self, mut a: Item, mut b: Item, depth: usize) {
        unsafe {
            match (a, b) {
                (Item::Node(p), Item::Node(q)) if p == q => return,
                (
                    Item::Pair { key, value, .. },
                    Item::Pair {
                        key: k, value: v, ..
                    },
                ) => return self.pairs(&[(key, value)], &[(k, v)]),
                _ => {}
            }
            if depth == DEPTHS {
                return self.pairs(&a.same_hash(), &b.same_hash());
            }
            a.place(key_place);
            b.place(key_place);
            let slots = |item: &Item| {
                let (pairs, children) = item.slots(depth);
                pairs | children
            };
            let (in_a, in_b) = (slots(&a), slots(&b));
            for bit in each_bit(in_a | in_b) {
                if in_a & in_b & bit != 0 {
                    self.walk(a.slot(bit), b.slot(bit), depth + 1);
                    continue;
                }
                let side = (in_a & bit == 0) as usize;
                for key in [a, b][side].slot(bit).keys() {
                    self.only_in(side, key);
                }
            }
        }
    }
}

/// The order in which a walk visits the slots of a tree. A flat map has only the
/// order of its keys.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum SlotOrder {
    Up,
    Down,
}

/// Calls `f` with every pair below the node at `depth`, downwards. It is faster
/// than `Entries`, which can stop.
pub(crate) unsafe fn each_pair_down(p: *const u64, depth: usize, f: &mut impl FnMut(u64, u64)) {
    unsafe {
        if depth == DEPTHS {
            let (p, n) = flat_parts(p as u64).expect("keys with one hash");
            for i in (0..n).rev() {
                f(*p.add(1 + i), *p.add(1 + n + i));
            }
            return;
        }
        let node = Node::at(p);
        let n = node.pair_count();
        let mut left = node.pairs() | node.children();
        let mut key = node.words.add(n);
        let mut child = node.words.add(node_words(node.header));
        while left != 0 {
            let bit = 1 << (31 - left.leading_zeros());
            left &= !bit;
            if node.pairs() & bit != 0 {
                key = key.sub(1);
                f(*key, *key.add(n));
            } else {
                child = child.sub(1);
                each_pair_down(*child as *const u64, depth + 1, f);
            }
        }
    }
}

/// A node on the path of a walk.
struct Level {
    pairs: u32,
    /// The slots that the walk has not left behind yet.
    left: u32,
    current: u32,
    pair_count: usize,
    /// The next key and the next child.
    key: *const u64,
    child: *const u64,
}

/// The pairs of a map. They are stale after a collection.
pub(crate) struct Entries {
    path: smallvec::SmallVec<[Level; 8]>,
    order: SlotOrder,
    /// The rest of a flat map.
    flat: *const u64,
    flat_size: usize,
    from: usize,
    to: usize,
}

impl Entries {
    pub(crate) unsafe fn of_flat(p: *const u64, n: usize) -> Entries {
        Entries {
            path: smallvec::SmallVec::new(),
            order: SlotOrder::Up,
            flat: p,
            flat_size: n,
            from: 0,
            to: n,
        }
    }

    pub(crate) unsafe fn of_tree(tree: *const u64, order: SlotOrder) -> Entries {
        let mut entries = unsafe { Entries::of_flat(std::ptr::null(), 0) };
        entries.order = order;
        unsafe { entries.enter(tree) };
        entries
    }

    /// The pairs below a node, or those in a flat map of keys with one hash.
    unsafe fn of_node(p: *const u64) -> Entries {
        match flat_parts(p as u64) {
            Some((p, n)) => unsafe { Entries::of_flat(p, n) },
            None => unsafe { Entries::of_tree(p, SlotOrder::Up) },
        }
    }

    /// The pairs of a tree from the position `place` on, upwards.
    pub(crate) unsafe fn from_place(tree: *const u64, place: u64) -> Entries {
        unsafe {
            let mut entries = Entries::of_tree(tree, SlotOrder::Up);
            for depth in 0..DEPTHS {
                let bit = slot_bit(place, depth);
                let level = entries.path.last_mut().expect("a node");
                let passed = level.left & (bit - 1);
                level.left &= !passed;
                level.key = level.key.add((passed & level.pairs).count_ones() as usize);
                level.child = (level.child).add((passed & !level.pairs).count_ones() as usize);
                if level.left & !level.pairs & bit == 0 {
                    break;
                }
                let child = level.take_child(bit, 1);
                entries.enter(child);
            }
            entries
        }
    }

    unsafe fn enter(&mut self, p: *const u64) {
        unsafe {
            // The walk can start at any depth, so the length of the path does not tell.
            if let Some((p, n)) = flat_parts(p as u64) {
                (self.flat, self.flat_size, self.from, self.to) = (p, n, 0, n);
                return;
            }
            let node = Node::at(p);
            let pair_count = node.pair_count();
            let (mut key, mut child) = (node.words, node.words.add(2 * pair_count));
            if self.order == SlotOrder::Down {
                key = key.wrapping_add(pair_count).wrapping_sub(1);
                let children = node.children().count_ones() as usize;
                child = child.wrapping_add(children).wrapping_sub(1);
            }
            self.path.push(Level {
                pairs: node.pairs(),
                left: node.pairs() | node.children(),
                current: 0,
                pair_count,
                key,
                child,
            });
        }
    }

    /// Goes to the next pair. Returns the number of pairs that must stay together
    /// with it: the keys with the same hash.
    #[inline]
    pub(crate) fn group(&mut self) -> usize {
        if self.from < self.to {
            return self.to - self.from;
        }
        loop {
            let Some(level) = self.path.last_mut() else {
                return 0;
            };
            if level.left == 0 {
                self.path.pop();
                continue;
            }
            let (bit, step) = match self.order {
                SlotOrder::Up => (level.left & level.left.wrapping_neg(), 1),
                SlotOrder::Down => (1 << (31 - level.left.leading_zeros()), -1),
            };
            if level.pairs & bit != 0 {
                level.current = bit;
                return 1;
            }
            unsafe {
                let child = level.take_child(bit, step);
                self.enter(child);
            }
            if self.from < self.to {
                return self.to - self.from;
            }
        }
    }

    /// The position of the pair that `group` went to.
    pub(crate) fn place(&self) -> u64 {
        (self.path.iter().enumerate()).fold(0, |place, (depth, level)| {
            place | (level.current.trailing_zeros() as u64) << (60 - 4 * depth)
        })
    }
}

impl Level {
    /// Leaves the slot `bit` behind, which holds the next child.
    unsafe fn take_child(&mut self, bit: u32, step: isize) -> *const u64 {
        let child = unsafe { *self.child as *const u64 };
        self.child = self.child.wrapping_offset(step);
        self.left &= !bit;
        self.current = bit;
        child
    }
}

impl Iterator for Entries {
    type Item = (u64, u64);

    #[inline]
    fn next(&mut self) -> Option<(u64, u64)> {
        if self.from == self.to && self.group() == 0 {
            return None;
        }
        unsafe {
            if self.from < self.to {
                let i = match self.order {
                    SlotOrder::Up => {
                        self.from += 1;
                        self.from - 1
                    }
                    SlotOrder::Down => {
                        self.to -= 1;
                        self.to
                    }
                };
                let key = self.flat.add(1 + i);
                return Some((*key, *key.add(self.flat_size)));
            }
            let level = self.path.last_mut()?;
            let pair = (*level.key, *level.key.add(level.pair_count));
            let step = if self.order == SlotOrder::Up { 1 } else { -1 };
            level.key = level.key.wrapping_offset(step);
            level.left &= !level.current;
            Some(pair)
        }
    }
}

/// The number of an iterator for a position. The slot of the root is in its lowest
/// bits, so that it is a small integer in most trees.
pub(crate) fn place_to_path(place: u64) -> u64 {
    reverse_slots(place)
}

pub(crate) fn path_to_place(path: u64) -> u64 {
    reverse_slots(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::collections::BTreeMap;

    thread_local! {
        /// The bits that are left of each hash, so that keys collide.
        static MASK: Cell<u64> = const { Cell::new(!0) };
    }

    pub(super) fn weaken(hash: u64) -> u64 {
        hash & MASK.get()
    }

    fn int(i: i64) -> u64 {
        (i << 3) as u64 | TAG_SMALL
    }

    fn memory(words: usize) -> *mut u64 {
        Box::leak(vec![0u64; words].into_boxed_slice()).as_mut_ptr()
    }

    fn build(pairs: &[(u64, u64)]) -> u64 {
        let plan = Build::plan(pairs.iter().map(|p| p.0));
        let to = memory(plan.words);
        let map = unsafe { plan.write(|i| pairs[i], to) };
        assert_eq!(words_of(map), plan.words);
        map
    }

    /// The words of a tree, or of the flat map.
    fn words_of(t: u64) -> usize {
        let p = t as *const u64;
        unsafe {
            let header = *p;
            let mut words = 1 + payload_words(header);
            if header & 0xff != KIND_MAP {
                let node = Node::at(p);
                for bit in each_bit(node.children()) {
                    words += words_of(node.child(bit) as u64);
                }
            }
            words
        }
    }

    fn put(map: u64, key: u64, value: u64) -> u64 {
        let tree = map as *const u64;
        unsafe {
            let Some(put) = Put::plan(tree, key, value) else {
                return map;
            };
            let to = memory(put.words + 1);
            *to.add(put.words) = POISON;
            let new = put.write(tree, key, value, to);
            assert_eq!(*to.add(put.words), POISON);
            new
        }
    }

    fn remove(map: u64, key: u64) -> u64 {
        let tree = map as *const u64;
        unsafe {
            let Some(removal) = Removal::plan(tree, key) else {
                return map;
            };
            let to = memory(removal.words + 1);
            *to.add(removal.words) = POISON;
            let new = removal.write(tree, key, to);
            assert_eq!(*to.add(removal.words), POISON);
            new
        }
    }

    fn merge(a: u64, b: u64) -> u64 {
        let (p, q) = (a as *const u64, b as *const u64);
        unsafe {
            let Some(merge) = Merge::plan(p, q) else {
                return b;
            };
            let to = memory(merge.words + 1);
            *to.add(merge.words) = POISON;
            let new = merge.write(p, q, to);
            assert_eq!(*to.add(merge.words), POISON);
            new
        }
    }

    fn of_model(model: &BTreeMap<i64, i64>) -> u64 {
        let pairs: Vec<_> = model.iter().map(|(&k, &v)| (int(k), int(v))).collect();
        build(&pairs)
    }

    /// The nodes must be those of a map that is built at once.
    fn check(map: u64, model: &BTreeMap<i64, i64>) {
        assert_eq!(mana_rt_eq_exact(map, of_model(model)), 1);
        let map = MapRef::of(map).expect("a map");
        assert_eq!(map.size(), model.len());
        for (&k, &v) in model {
            assert_eq!(map.get(int(k)), Some(int(v)));
        }
        let up: Vec<_> = map.entries(SlotOrder::Up).collect();
        let mut down: Vec<_> = map.entries(SlotOrder::Down).collect();
        if matches!(map, MapRef::Tree(_)) {
            down.reverse();
        }
        assert_eq!(up, down);
        assert_eq!(up.len(), model.len());
    }

    /// The steps of a random walk.
    fn random(seed: u64) -> impl FnMut(u64) -> i64 {
        let mut state = seed;
        move |below| {
            state = state.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(1);
            ((state >> 33) % below) as i64
        }
    }

    fn with_masks(test: impl Fn()) {
        for mask in [!0, 0, 1, 0xF0, 0x3003, 0xF << 60, 0x8000_0000_0000_0001] {
            MASK.set(mask);
            test();
        }
        MASK.set(!0);
    }

    #[test]
    fn updates_give_the_nodes_of_a_map_that_is_built_at_once() {
        with_masks(|| {
            let mut random = random(7);
            let mut model: BTreeMap<i64, i64> = (0..40).map(|i| (i, i)).collect();
            let mut map = of_model(&model);
            for _ in 0..1500 {
                let (key, value) = (random(120), random(3));
                if random(2) == 0 {
                    map = put(map, int(key), int(value));
                    model.insert(key, value);
                } else if model.len() > MAP_FLAT_MAX + 1 {
                    map = remove(map, int(key));
                    model.remove(&key);
                }
                check(map, &model);
            }
        });
    }

    #[test]
    fn a_merge_takes_the_pairs_of_the_second_map() {
        with_masks(|| {
            let mut random = random(11);
            for _ in 0..60 {
                let mut side = || -> BTreeMap<i64, i64> {
                    let pairs = (0..120).map(|_| (random(150), random(3)));
                    pairs.chain((0..33).map(|i| (i, 9))).collect()
                };
                let (a, b) = (side(), side());
                let mut both = a.clone();
                both.extend(&b);
                check(merge(of_model(&a), of_model(&b)), &both);
                let map = of_model(&b);
                assert_eq!(merge(map, map), map);
                let part = b.iter().take(40).map(|(&k, &v)| (k, v)).collect();
                assert_eq!(merge(of_model(&part), map), map);
            }
        });
    }

    #[test]
    fn a_merge_counts_the_keys_of_shared_nodes_once() {
        with_masks(|| {
            let base: BTreeMap<i64, i64> = (0..60).map(|i| (i, i)).collect();
            let map = of_model(&base);
            for key in 0..80 {
                let mut both = base.clone();
                both.extend([(key, 100), (90, 200)]);
                let merged = merge(put(map, int(key), int(100)), put(map, int(90), int(200)));
                // The second map wins, so an update of a shared key is undone.
                if key < 60 {
                    both.insert(key, key);
                }
                check(merged, &both);
            }
        });
    }

    #[test]
    fn the_last_of_equal_keys_wins() {
        with_masks(|| {
            let pairs: Vec<_> = (0..200).map(|i| (int(i % 50), int(i))).collect();
            check(build(&pairs), &(0..50).map(|k| (k, k + 150)).collect());
            let pairs: Vec<_> = (0..200).map(|i| (int(i % 20), int(i))).collect();
            check(build(&pairs), &(0..20).map(|k| (k, k + 180)).collect());
        });
    }

    #[test]
    fn the_order_of_two_maps_is_that_of_their_sorted_pairs() {
        with_masks(|| {
            let mut random = random(3);
            let base: BTreeMap<i64, i64> = (0..60).map(|i| (2 * i, 0)).collect();
            for _ in 0..200 {
                let mut side = || {
                    let mut map = base.clone();
                    for _ in 0..random(3) {
                        map.remove(&(2 * random(60)));
                    }
                    while map.len() < 60 {
                        map.insert(random(120), 0);
                    }
                    map.insert(2 * random(60), random(3));
                    map
                };
                let (a, b) = (side(), side());
                let sides = |m: &BTreeMap<i64, i64>| {
                    let keys: Vec<i64> = m.keys().copied().collect();
                    (m.len(), keys, m.values().copied().collect::<Vec<_>>())
                };
                let order = compare_terms(of_model(&a), of_model(&b), false);
                assert_eq!(order, sides(&a).cmp(&sides(&b)));
            }
        });
    }

    #[test]
    fn a_position_finds_its_pair_again() {
        with_masks(|| {
            let map = of_model(&(0..300).map(|i| (i, i)).collect());
            let tree = map as *const u64;
            unsafe {
                let mut all = Entries::of_tree(tree, SlotOrder::Up);
                loop {
                    let group = all.group();
                    if group == 0 {
                        break;
                    }
                    let path = place_to_path(all.place());
                    let mut from = Entries::from_place(tree, path_to_place(path));
                    for _ in 0..group {
                        assert_eq!(from.next(), all.next());
                    }
                }
            }
        });
    }

    fn boxed(words: &[u64]) -> u64 {
        Box::leak(words.to_vec().into_boxed_slice()).as_ptr() as u64
    }

    fn cons(head: u64, tail: u64) -> u64 {
        boxed(&[head, tail]) | TAG_CONS
    }

    fn list(elems: &[u64], tail: u64) -> u64 {
        elems
            .iter()
            .rev()
            .fold(tail, |tail, &head| cons(head, tail))
    }

    fn tuple(elems: &[u64]) -> u64 {
        let header = (elems.len() as u64) << 8 | KIND_TUPLE;
        boxed(&[&[header], elems].concat())
    }

    fn binary(bytes: &[u8]) -> u64 {
        let mut words = vec![(bytes.len() as u64) << 8 | KIND_BIN];
        words.extend(bytes.chunks(8).map(|c| {
            let mut word = [0; 8];
            word[..c.len()].copy_from_slice(c);
            u64::from_le_bytes(word)
        }));
        boxed(&words)
    }

    /// The expected values are those of `erts_debug:get_internal_state/1` with
    /// `{internal_hash, Term}`.
    #[test]
    fn the_hash_is_that_of_beam() {
        let float = boxed(&[KIND_FLOAT, 1.5f64.to_bits()]);
        let big = boxed(&[2 << 9 | KIND_BIGNUM, 0, 1 << 36]);
        let negative = boxed(&[2 << 9 | 1 << 8 | KIND_BIGNUM, 0, 1 << 6]);
        let chars: Vec<u64> = b"abcdef".iter().map(|&b| int(b as i64)).collect();
        let cases = [
            (int(1), 7938660269479274665),
            (int(-1), 7256831767414464289),
            (int(1 << 59), 17530414456162842989),
            (NIL, 16046243290777390298),
            (tuple(&[NIL, int(1)]), 2827042895843778063),
            (list(&[NIL], NIL), 7939938580689537527),
            (binary(b"abc"), 3326404742329036495),
            (binary(&[b'x'; 40]), 13403230572271172982),
            (float, 15485676177230109356),
            (tuple(&[int(1), binary(b"a")]), 12233020891015967231),
            (list(&chars, NIL), 4614634350598110793),
            (
                list(&[int(1), tuple(&[int(2)]), int(3)], NIL),
                13970862333373577675,
            ),
            (big, 16793031905690389638),
            (negative, 4126774506810463289),
            (tuple(&[]), 4510301282025278020),
            (list(&[int(1000)], int(2)), 12767862062945017392),
        ];
        for (i, (term, hash)) in cases.into_iter().enumerate() {
            assert_eq!(internal_hash(term), hash, "case {i}");
        }
    }
}
