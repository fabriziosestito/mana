//! The flag `max_heap_size`. No part of the old space belongs to one process, so
//! the heap of a process is what a trace from its roots finds. Only a process
//! with a limit pays for the trace. It runs when the process has allocated what
//! it may still grow, at a point where a collection could run.

use super::*;

const KILL: u64 = 1;
const ERROR_LOGGER: u64 = 2;
const INCLUDE_SHARED_BINARIES: u64 = 4;
const FLAG_BITS: u32 = 3;

/// A limit in one word: the flags, and then the size in words. The size 0 is no
/// limit.
#[derive(Clone, Copy)]
pub(crate) struct HeapLimit(u64);

/// The limit that a new process gets. Its flags are the defaults for a limit
/// that does not name them.
static SYSTEM_LIMIT: AtomicU64 = AtomicU64::new(KILL | ERROR_LOGGER);

impl HeapLimit {
    pub(crate) fn of_system() -> HeapLimit {
        HeapLimit(SYSTEM_LIMIT.load(Ordering::Relaxed))
    }

    /// Returns the old limit.
    pub(crate) fn set_for_system(self) -> HeapLimit {
        HeapLimit(SYSTEM_LIMIT.swap(self.0, Ordering::Relaxed))
    }

    /// A size, or a map with a size and flags.
    pub(crate) fn parse(t: u64) -> Option<HeapLimit> {
        let mut flags = HeapLimit::of_system().flags();
        let mut size = t;
        if let Some((map, n)) = map_parts(t) {
            let value = |key: &[u8]| {
                let i = map_index(map, n, atom_intern(key)).ok()?;
                Some(unsafe { *map.add(1 + n + i) })
            };
            size = value(b"size")?;
            for (key, flag) in [
                (&b"kill"[..], KILL),
                (b"error_logger", ERROR_LOGGER),
                (b"include_shared_binaries", INCLUDE_SHARED_BINARIES),
            ] {
                match value(key) {
                    None => {}
                    Some(v) if v == known().true_a => flags |= flag,
                    Some(v) if v == known().false_a => flags &= !flag,
                    Some(_) => return None,
                }
            }
        }
        let size = usize::try_from(small_int(size)?).ok()?;
        // The sizes in between are too small for the heap of a new process, and
        // the largest are no small integers on BEAM.
        (size == 0 || (MIN_HEAP_SIZE..1 << 59).contains(&size))
            .then_some(HeapLimit(((size as u64) << FLAG_BITS) | flags))
    }

    fn flags(self) -> u64 {
        self.0 & ((1 << FLAG_BITS) - 1)
    }

    pub(crate) fn size(self) -> usize {
        (self.0 >> FLAG_BITS) as usize
    }

    pub(crate) fn term(self, ctx: &mut ProcCtx) -> Promoted {
        let flag = |flag| {
            let k = known();
            Promoted::immediate(if self.0 & flag != 0 {
                k.true_a
            } else {
                k.false_a
            })
        };
        let size = Promoted::immediate(((self.size() as u64) << 3) | TAG_SMALL);
        let pairs: [(&[u8], Promoted); 4] = [
            (b"error_logger", flag(ERROR_LOGGER)),
            (b"include_shared_binaries", flag(INCLUDE_SHARED_BINARIES)),
            (b"kill", flag(KILL)),
            (b"size", size),
        ];
        shared_atom_map(ctx, &pairs)
    }
}

/// The setting of a process.
pub(crate) struct ProcessLimit {
    limit: AtomicU64,
    /// The words that the process allocates before the next trace. Only the
    /// process itself uses it.
    budget: AtomicUsize,
    /// The limit ended the process.
    reached: AtomicBool,
}

impl ProcessLimit {
    pub(crate) fn new(limit: HeapLimit) -> ProcessLimit {
        ProcessLimit {
            limit: AtomicU64::new(limit.0),
            budget: AtomicUsize::new(limit.size()),
            reached: AtomicBool::new(false),
        }
    }

    pub(crate) fn get(&self) -> HeapLimit {
        HeapLimit(self.limit.load(Ordering::Relaxed))
    }

    pub(crate) fn reached(&self) -> bool {
        self.reached.load(Ordering::Relaxed)
    }

    fn spend(&self, words: usize) {
        let left = self.budget.load(Ordering::Relaxed).saturating_sub(words);
        self.budget.store(left, Ordering::Relaxed);
    }
}

fn nursery_end(ctx: &ProcCtx) -> *mut u64 {
    unsafe { ctx.nursery_start.add(ctx.nursery_words) }
}

/// Sets the flag of the current process and returns the old value.
pub(crate) fn set_heap_limit(ctx: &mut ProcCtx, limit: HeapLimit) -> HeapLimit {
    unwatch_heap(ctx);
    let process = &cur_proc(ctx).origin.max_heap_size;
    let old = process.get();
    process.limit.store(limit.0, Ordering::Relaxed);
    // The process can already be too large.
    process.budget.store(0, Ordering::Relaxed);
    watch_heap(ctx);
    old
}

/// Lowers the end of the nursery for a process with a limit, so that it calls
/// `mana_rt_alloc_slow` when its budget is used up.
pub(crate) fn watch_heap(ctx: &mut ProcCtx) {
    let process = &cur_proc(ctx).origin.max_heap_size;
    if process.get().size() == 0 {
        return;
    }
    let end = nursery_end(ctx);
    let space = (end as usize).saturating_sub(ctx.heap_top as usize) / 8;
    let budget = process.budget.load(Ordering::Relaxed);
    ctx.watched_from = ctx.heap_top;
    ctx.heap_end = if budget < space {
        unsafe { ctx.heap_top.add(budget) }
    } else {
        end
    };
}

/// Takes what the current process allocated from its budget. Returns whether
/// it has a limit.
pub(crate) fn unwatch_heap(ctx: &mut ProcCtx) -> bool {
    if ctx.watched_from.is_null() {
        return false;
    }
    let words = (ctx.heap_top as usize - ctx.watched_from as usize) / 8;
    cur_proc(ctx).origin.max_heap_size.spend(words);
    ctx.watched_from = std::ptr::null_mut();
    ctx.heap_end = nursery_end(ctx);
    true
}

/// Allocates for a process with a limit, or returns `None` if the nursery is
/// full.
pub(crate) fn alloc_watched(ctx: &mut ProcCtx, words: usize) -> Option<*mut u64> {
    if !unwatch_heap(ctx) {
        return None;
    }
    let budget = &cur_proc(ctx).origin.max_heap_size.budget;
    if budget.load(Ordering::Relaxed) < words {
        check_heap(ctx);
    }
    let p = ctx.heap_top;
    let space = (ctx.heap_end as usize - p as usize) / 8;
    watch_heap(ctx);
    if words > space {
        return None;
    }
    ctx.heap_top = unsafe { p.add(words) };
    Some(p)
}

/// Ends the current process if its heap is larger than its limit.
fn check_heap(ctx: &mut ProcCtx) {
    let p = cur_proc(ctx);
    let limit = p.origin.max_heap_size.get();
    let words = heap_words(ctx, limit);
    let excess = words > limit.size();
    // A part of the limit at least, so that a process near its limit does not
    // trace all the time.
    let mut budget = match excess {
        true => words,
        false => (limit.size() - words).max(limit.size() / 4),
    };
    if excess && limit.0 & ERROR_LOGGER != 0 {
        eprintln!(
            "mana: process <0.{}.0> reached its maximum heap size of {} words",
            ctx.current,
            limit.size()
        );
    }
    if excess && limit.0 & KILL != 0 {
        let killed = Promoted::immediate(known().killed);
        p.lstate.lock().pending_kill.get_or_insert(killed);
        p.origin
            .max_heap_size
            .reached
            .store(true, Ordering::Relaxed);
        budget = usize::MAX;
    }
    p.origin
        .max_heap_size
        .budget
        .store(budget, Ordering::Relaxed);
    if budget == usize::MAX {
        // The process yields at its next call, and the scheduler ends it.
        ctx.reductions = ctx.reductions.min(0);
    }
}

/// The live words of the current process. A trace that ends the process stops
/// when it has found more than the limit. It skips the rows of ets, the literals, and what else is
/// outside of the heaps. A large binary counts as a reference to it.
fn heap_words(ctx: &ProcCtx, limit: HeapLimit) -> usize {
    /// BEAM keeps larger binaries outside of the heap, behind an object of
    /// `LARGE_BIN_WORDS`.
    const HEAP_BIN_BYTES: u64 = 64;
    const LARGE_BIN_WORDS: usize = 3;

    let p = cur_proc(ctx);
    let mut words = 0;
    let mut found = vec![ctx.exc_class, ctx.exc_reason];
    let mut frame = ctx.roots_head as *const u64;
    while !frame.is_null() {
        let slots = unsafe { std::slice::from_raw_parts(frame.add(2), *frame.add(1) as usize) };
        found.extend(slots);
        frame = unsafe { *frame } as *const u64;
    }
    for &(key, value) in p.pdict.lock().entries() {
        words += 2;
        found.extend([key, value]);
    }
    drain_ingress(p);
    let queue_data = p.origin.message_queue_data.load(Ordering::Relaxed);
    if queue_data != atom_intern(b"off_heap") {
        found.extend(p.mailbox.iter());
    }
    let most = match limit.0 & KILL {
        0 => usize::MAX,
        _ => limit.size(),
    };
    let mut seen = Seen::new(ctx);
    while let Some(t) = found.pop() {
        if words > most {
            break;
        }
        let is_cons = t & TAG_MASK == TAG_CONS;
        if t == 0 || t == NIL || !is_cons && t & TAG_MASK != TAG_BOXED {
            continue;
        }
        let object = (t & !TAG_MASK) as *mut u64;
        if !seen.insert(object as usize) {
            continue;
        }
        let header = unsafe { *object };
        words += match header & 0xff {
            _ if is_cons => 2,
            KIND_BIN
                if (header & !BIN_BUFFER) >> 8 > HEAP_BIN_BYTES
                    && limit.0 & INCLUDE_SHARED_BINARIES == 0 =>
            {
                LARGE_BIN_WORDS
            }
            _ => 1 + payload_words(header),
        };
        unsafe { scan_fields(object, is_cons, &mut |field| found.push(*field)) };
    }
    words
}

/// The objects that a trace has found: a bit for each word of the heaps.
struct Seen {
    /// The spaces in the order of their addresses.
    spaces: Vec<SeenSpace>,
}

struct SeenSpace {
    start: usize,
    end: usize,
    /// Empty until the trace finds an object in the space.
    bits: Vec<u64>,
}

impl Seen {
    fn new(ctx: &ProcCtx) -> Seen {
        let space = |start: *mut u64, end: *mut u64| SeenSpace {
            start: start as usize,
            end: end as usize,
            bits: Vec::new(),
        };
        let mut spaces: Vec<_> = (ctx.global.old.lock().chunks.iter())
            .map(|chunk| space(chunk.start, chunk.top))
            .collect();
        spaces.push(space(ctx.nursery_start, ctx.heap_top));
        spaces.sort_unstable_by_key(|space| space.start);
        Seen { spaces }
    }

    /// Whether the object is new and in one of the heaps.
    fn insert(&mut self, object: usize) -> bool {
        let after = self.spaces.partition_point(|space| space.start <= object);
        let Some(space) = after.checked_sub(1).map(|i| &mut self.spaces[i]) else {
            return false;
        };
        if object >= space.end {
            return false;
        }
        if space.bits.is_empty() {
            space.bits = vec![0; ((space.end - space.start) / 8).div_ceil(64)];
        }
        let place = (object - space.start) / 8;
        let bit = 1 << (place % 64);
        let word = &mut space.bits[place / 64];
        let new = *word & bit == 0;
        *word |= bit;
        new
    }
}

/// `erlang:garbage_collect/0`. Only a limit makes it observable.
#[no_mangle]
pub extern "C" fn mana_rt_garbage_collect(ctx: *mut ProcCtx) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if unwatch_heap(ctx) {
        check_heap(ctx);
        watch_heap(ctx);
        if cur_proc(ctx).lstate.lock().pending_kill.is_some() {
            suspend_current(ctx); // The scheduler ends the process.
        }
    }
    known().true_a
}
