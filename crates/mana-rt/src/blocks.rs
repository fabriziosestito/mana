//! Terms outside the heap: the rows of ets, the persistent terms, the environment
//! of the applications, the messages of timers and the tags of monitors.
//!
//! A lookup returns a pointer into a block and copies nothing, so the owner of a
//! block cannot free it. It drops the block, and the next major collection frees
//! the memory if it finds no pointer into it.

use std::cell::RefCell;
use std::collections::btree_map::{BTreeMap, Entry};
use std::marker::PhantomData;
use std::ops::Range;

use super::*;

/// The owner of a copy of a term. The copy never moves, and `term` stays valid
/// while the owner is alive. After that it is a term like any other: it must be
/// a root at the next point that can collect.
///
/// The copy is complete, so a collection need not look into a block.
pub(crate) struct Block(u64);

impl Block {
    pub(crate) fn copy(t: u64) -> Block {
        let words = copied_words(t);
        if words == 0 {
            return Block(t);
        }
        let base = alloc_space(1 + words);
        unsafe {
            *base = words as u64;
            Block(copy_to(t, &mut base.add(1)))
        }
    }

    /// The copy of a tuple with these fields.
    pub(crate) fn of_tuple(fields: &[Term]) -> Block {
        let words = |field: &Term| copied_words(unsafe { field.raw() });
        let words = 1 + fields.len() + fields.iter().map(words).sum::<usize>();
        let base = alloc_space(1 + words);
        unsafe {
            *base = words as u64;
            let tuple = base.add(1);
            *tuple = ((fields.len() as u64) << 8) | KIND_TUPLE;
            let mut top = tuple.add(1 + fields.len());
            for (i, field) in fields.iter().enumerate() {
                *tuple.add(1 + i) = copy_to(field.raw(), &mut top);
            }
            Block(tuple as u64)
        }
    }

    pub(crate) fn of(t: Term) -> Block {
        Block::copy(unsafe { t.raw() })
    }

    pub(crate) fn term(&self) -> u64 {
        self.0
    }

    /// The term, which stays valid without its owner while `hold` is borrowed.
    pub(crate) fn read<'h>(&self, _hold: &'h impl Hold) -> Term<'h> {
        unsafe { Term::from_raw(self.0) }
    }

    /// The first word of the block is the number of the others, and the term
    /// follows it. An immediate term has no block.
    fn base(&self) -> Option<*const u64> {
        let is_pointer = !is_immediate(self.0) && self.0 != 0;
        is_pointer.then(|| unsafe { ((self.0 & !TAG_MASK) as *const u64).sub(1) })
    }

    /// The size of the term.
    pub(crate) fn words(&self) -> usize {
        self.base().map_or(0, |base| unsafe { *base } as usize)
    }

    /// A term that is never freed.
    pub(crate) fn leak(self) -> u64 {
        std::mem::ManuallyDrop::new(self).0
    }
}

impl Drop for Block {
    fn drop(&mut self) {
        if let Some(base) = self.base() {
            retire(Retired {
                base: base as usize,
                words: 1 + self.words(),
                epoch: EPOCH.load(Ordering::SeqCst),
            });
        }
    }
}

fn copied_words(t: u64) -> usize {
    let mut total = 0;
    let mut cur = t;
    while cur & TAG_MASK == TAG_CONS {
        let cell = (cur & !TAG_MASK) as *const u64;
        total += 2 + copied_words(unsafe { *cell });
        cur = unsafe { *cell.add(1) };
    }
    if cur & TAG_MASK != TAG_BOXED || cur == 0 {
        return total;
    }
    let p = cur as *mut u64;
    unsafe {
        if *p & 0xff == KIND_SUBBIN {
            return total + 1 + bin_bytes_unguarded(cur).len().div_ceil(8);
        }
        total += 1 + payload_words(*p);
        scan_fields(p, false, &mut |field| total += copied_words(*field));
    }
    total
}

unsafe fn bump(top: &mut *mut u64, words: usize) -> *mut u64 {
    let p = *top;
    *top = unsafe { p.add(words) };
    p
}

/// Copies the term to `top`, where `copied_words` are free.
unsafe fn copy_to(t: u64, top: &mut *mut u64) -> u64 {
    unsafe {
        // A loop, because a long list would overflow the stack.
        let mut head = 0;
        let mut link: *mut u64 = &mut head;
        let mut cur = t;
        while cur & TAG_MASK == TAG_CONS {
            let from = (cur & !TAG_MASK) as *const u64;
            let cell = bump(top, 2);
            *link = cell as u64 | TAG_CONS;
            link = cell.add(1);
            *cell = copy_to(*from, top);
            cur = *from.add(1);
        }
        *link = cur;
        if cur & TAG_MASK != TAG_BOXED || cur == 0 {
            return head;
        }
        let from = cur as *const u64;
        if *from & 0xff == KIND_SUBBIN {
            let bytes = bin_bytes_unguarded(cur);
            let words = 1 + bytes.len().div_ceil(8);
            let bin = bump(top, words);
            *bin.add(words - 1) = 0;
            *bin = ((bytes.len() as u64) << 8) | KIND_BIN;
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), bin.add(1).cast(), bytes.len());
            *link = bin as u64;
            return head;
        }
        let words = 1 + payload_words(*from);
        let new = bump(top, words);
        std::ptr::copy_nonoverlapping(from, new, words);
        scan_fields(new, false, &mut |field| *field = copy_to(*field, top));
        *link = new as u64;
        head
    }
}

/// A block without an owner.
struct Retired {
    base: usize,
    words: usize,
    /// The value of `EPOCH` at the drop.
    epoch: u64,
}

#[derive(Default)]
struct Batch {
    blocks: Vec<Retired>,
    words: usize,
}

/// A thread collects this much before it takes the lock of `RETIRED`.
const BATCH_WORDS: usize = 4096;

thread_local! {
    static BATCH: RefCell<Batch> = const {
        RefCell::new(Batch {
            blocks: Vec::new(),
            words: 0,
        })
    };
}

/// No other lock is taken under this one.
static RETIRED: Mutex<Vec<Retired>> = Mutex::new(Vec::new());

/// The size of the blocks in `RETIRED`. It changes under that lock.
static RETIRED_WORDS: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn retired_words() -> usize {
    RETIRED_WORDS.load(Ordering::Relaxed)
}

fn retire(block: Retired) {
    BATCH.with_borrow_mut(|batch| {
        batch.words += block.words;
        batch.blocks.push(block);
        if batch.words >= BATCH_WORDS {
            batch.flush();
        }
    });
}

impl Batch {
    fn flush(&mut self) {
        let mut retired = RETIRED.lock();
        retired.append(&mut self.blocks);
        RETIRED_WORDS.fetch_add(std::mem::take(&mut self.words), Ordering::Relaxed);
    }
}

/// The number of pins so far.
static EPOCH: AtomicU64 = AtomicU64::new(0);

const NO_PIN: u64 = u64::MAX;

/// Keeps every block alive that has an owner now or gets one while the pin is
/// alive. A scan of a table holds one instead of a root for each row. The
/// process must not suspend, because the pin belongs to the scheduler.
pub(crate) struct Pin {
    pins: &'static Pins,
    /// Another thread must not drop it.
    scheduler: PhantomData<*const ()>,
}

/// The pins of one scheduler. Only its thread changes them.
pub(crate) struct Pins {
    /// The epoch of the first pin of those that are alive, or `NO_PIN`.
    epoch: AtomicU64,
    alive: AtomicUsize,
}

impl Pins {
    pub(crate) fn new() -> Pins {
        Pins {
            epoch: AtomicU64::new(NO_PIN),
            alive: AtomicUsize::new(0),
        }
    }
}

impl Pin {
    pub(crate) fn new(ctx: &ProcCtx) -> Pin {
        Pin::among(&ctx.global.scheds[ctx.sched_id].pins)
    }

    fn among(pins: &'static Pins) -> Pin {
        if pins.alive.fetch_add(1, Ordering::Relaxed) == 0 {
            // Before the scan takes the lock of the table. A drop of one of its rows
            // comes after that lock, so it reads this epoch or a later one.
            let epoch = EPOCH.fetch_add(1, Ordering::SeqCst) + 1;
            pins.epoch.store(epoch, Ordering::SeqCst);
        }
        Pin {
            pins,
            scheduler: PhantomData,
        }
    }
}

impl Drop for Pin {
    fn drop(&mut self) {
        // The pins can end in any order.
        if self.pins.alive.fetch_sub(1, Ordering::Relaxed) == 1 {
            self.pins.epoch.store(NO_PIN, Ordering::SeqCst);
        }
    }
}

unsafe impl Hold for Pin {}

/// The retired blocks during one major collection.
pub(crate) struct Suspects {
    /// By address.
    blocks: Vec<Retired>,
    in_use: Vec<bool>,
    range: Range<usize>,
    pub(crate) words_in_use: usize,
}

impl Suspects {
    pub(crate) fn take() -> Suspects {
        BATCH.with_borrow_mut(Batch::flush);
        let mut blocks = {
            let mut retired = RETIRED.lock();
            RETIRED_WORDS.store(0, Ordering::Relaxed);
            std::mem::take(&mut *retired)
        };
        // Stable: it is fast on the sorted run that the last collection left.
        blocks.sort_by_key(|block| block.base);
        let start = blocks.first().map_or(0, |block| block.base);
        let end = blocks.last().map_or(0, Retired::end);
        Suspects {
            in_use: vec![false; blocks.len()],
            blocks,
            range: start..end,
            words_in_use: 0,
        }
    }

    /// The block that `addr` points into.
    fn find(&self, addr: u64) -> Option<usize> {
        let addr = addr as usize;
        if !self.range.contains(&addr) {
            return None;
        }
        let after = self.blocks.partition_point(|block| block.base <= addr);
        (addr < self.blocks[after - 1].end()).then_some(after - 1)
    }

    pub(crate) fn mark(&mut self, addr: u64) {
        if let Some(i) = self.find(addr) {
            self.mark_block(i);
        }
    }

    fn mark_block(&mut self, i: usize) {
        if !std::mem::replace(&mut self.in_use[i], true) {
            self.words_in_use += self.blocks[i].words;
        }
    }

    pub(crate) fn mark_pinned(&mut self, g: &Global) {
        let pins = (g.scheds.iter()).map(|s| s.pins.epoch.load(Ordering::SeqCst));
        let oldest = pins.min().unwrap_or(NO_PIN);
        for i in 0..self.blocks.len() {
            if self.blocks[i].epoch >= oldest {
                self.mark_block(i);
            }
        }
    }

    /// Whether `addr` points into a block that this collection frees.
    pub(crate) fn is_garbage(&self, addr: u64) -> bool {
        self.find(addr).is_some_and(|i| !self.in_use[i])
    }

    /// Retires the blocks in use again and returns the others.
    pub(crate) fn split(self) -> Garbage {
        let mut in_use = self.in_use.iter();
        let (mut kept, garbage) =
            (self.blocks.into_iter()).partition(|_| in_use.next() == Some(&true));
        let mut retired = RETIRED.lock();
        retired.append(&mut kept);
        RETIRED_WORDS.fetch_add(self.words_in_use, Ordering::Relaxed);
        Garbage(garbage)
    }
}

impl Retired {
    fn end(&self) -> usize {
        self.base + self.words * 8
    }
}

/// Blocks that no pointer reaches.
pub(crate) struct Garbage(Vec<Retired>);

impl Garbage {
    pub(crate) fn free(self, with_poison: bool) {
        for block in self.0 {
            let base = block.base as *mut u64;
            unsafe {
                if with_poison {
                    poison(base, base.add(block.words));
                }
                free_space(base, block.words);
            }
        }
    }
}

/// A map that owns its keys and values.
pub(crate) struct TermMap(BTreeMap<Key<'static>, (Block, Block)>);

impl TermMap {
    pub(crate) const fn new() -> TermMap {
        TermMap(BTreeMap::new())
    }

    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    pub(crate) fn get(&self, key: Term) -> Option<&Block> {
        // Only for the comparison.
        let key = unsafe { Key::ordered(key, true).into_stored() };
        let (_, value) = self.0.get(&key)?;
        Some(value)
    }

    /// Whether the key was not there.
    pub(crate) fn insert(&mut self, key: Term, value: Block) -> bool {
        let key = Block::of(key);
        // The map owns the block of the key. An equal key that is there stays, with
        // its own block, so this must not replace the pair.
        let stored = unsafe { Key::ordered(Term::from_raw(key.term()), true).into_stored() };
        match self.0.entry(stored) {
            Entry::Vacant(place) => {
                place.insert((key, value));
                true
            }
            Entry::Occupied(mut same) => {
                same.get_mut().1 = value;
                false
            }
        }
    }

    /// Whether the key was there.
    pub(crate) fn remove(&mut self, key: Term) -> bool {
        // Only for the comparison.
        let key = unsafe { Key::ordered(key, true).into_stored() };
        self.0.remove(&key).is_some()
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (&Block, &Block)> + '_ {
        self.0.values().map(|(key, value)| (key, value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pin_outlives_an_older_one() {
        let pins: &Pins = Box::leak(Box::new(Pins::new()));
        let first = Pin::among(pins);
        let second = Pin::among(pins);
        drop(first);
        assert_ne!(pins.epoch.load(Ordering::SeqCst), NO_PIN);
        drop(second);
        assert_eq!(pins.epoch.load(Ordering::SeqCst), NO_PIN);
    }
}
