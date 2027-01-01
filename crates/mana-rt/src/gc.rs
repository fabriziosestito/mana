use super::*;

pub(crate) const POISON: u64 = 0xdead_beef_dead_bee5;

#[inline]
pub(crate) fn valid_kind(header: u64) -> bool {
    matches!(
        header & 0xff,
        KIND_TUPLE
            | KIND_FLOAT
            | KIND_FUN
            | KIND_BIGNUM
            | KIND_MAP
            | KIND_MAP_TREE
            | KIND_MAP_NODE
            | KIND_BIN
            | KIND_SUBBIN
    )
}

#[inline]
pub(crate) unsafe fn checked_words(phase: &str, p: *const u64, limit: *const u64) -> usize {
    let header = unsafe { *p };
    if !valid_kind(header) {
        gc_abort(phase, p as u64, header, "invalid header kind");
    }
    let words = 1 + payload_words(header);
    if unsafe { p.add(words) } > limit {
        gc_abort(
            phase,
            p as u64,
            header,
            "object runs past the end of its space",
        );
    }
    words
}

pub(crate) fn gc_abort(phase: &str, addr: u64, word: u64, why: &str) -> ! {
    eprintln!(
        "mana: heap corruption during {}: {} (address {:#x}, word {:#x}). \
         A runtime helper held a term across an allocation, or stored a young \
         term into old space without promotion.",
        phase, why, addr, word
    );
    std::process::exit(70)
}

pub(crate) unsafe fn poison(start: *mut u64, end: *mut u64) {
    let mut p = start;
    while p < end {
        unsafe {
            *p = POISON;
            p = p.add(1);
        }
    }
}

pub(crate) fn term_in_nursery(ctx: &ProcCtx, t: u64) -> bool {
    match t & TAG_MASK {
        TAG_CONS => in_my_nursery(ctx, t & !TAG_MASK),
        TAG_BOXED if t != 0 => in_my_nursery(ctx, t),
        _ => false,
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_alloc_slow(ctx: *mut ProcCtx, words: u64) -> *mut u64 {
    let ctx = unsafe { &mut *ctx };
    let words = words as usize;
    if let Some(p) = alloc_watched(ctx, words) {
        return p;
    }
    park_if_stw(ctx);
    let promoted = minor_collect(ctx);
    major_collect_if_full(ctx);
    let grow_to = if words > ctx.nursery_words {
        usize::max(ctx.nursery_words * 2, words * 2)
    } else if promoted > ctx.nursery_words / 16 && ctx.nursery_words < MAX_NURSERY_WORDS {
        ctx.nursery_words * 2
    } else {
        0
    };
    let must_grow = words * 2 > ctx.nursery_words;
    if grow_to > 0 && (nursery_words_override().is_none() || must_grow) {
        unsafe { free_space(ctx.nursery_start, ctx.nursery_words) };
        let nursery = alloc_space(grow_to);
        ctx.nursery_start = nursery;
        ctx.nursery_words = grow_to;
        ctx.heap_top = nursery;
        ctx.heap_end = unsafe { nursery.add(grow_to) };
        if !ctx.watched_from.is_null() {
            watch_heap(ctx);
        }
    }
    unsafe {
        let p = ctx.heap_top;
        ctx.heap_top = ctx.heap_top.add(words);
        p
    }
}

/// Allocates a part of the reason of an exception. A raise is not a point where a
/// collection can run, so the part is in the old space. Its fields can be young,
/// and the next minor collection reads them through `fresh_reasons`.
#[no_mangle]
pub extern "C" fn mana_rt_alloc_reason(ctx: *mut ProcCtx, words: u64, is_cons: u64) -> *mut u64 {
    let ctx = unsafe { &mut *ctx };
    let p = alloc_shared(ctx, words as usize);
    ctx.fresh_reasons.push((p as usize, is_cons != 0));
    p
}

/// Which root frames a walk visits.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Frames {
    All,
    /// Those that can hold a term of the nursery. The walk marks them, so only a
    /// minor collection may ask for them.
    Fresh,
}

/// In the length of a root frame: a minor collection has visited it. A function
/// writes the length when it links its frame, which removes the mark.
const FRAME_VISITED: u64 = 1 << 63;

/// Visits the slots of the root frames from `head` on.
///
/// Only the newest frame changes, because the function of an older one waits for
/// a call. So if a frame has the mark, the ones behind it have not changed since
/// that collection, which left no term of the nursery in them. Without this, deep
/// recursion that allocates would take quadratic time.
pub(crate) unsafe fn walk_frames(head: u64, frames: Frames, mut f: impl FnMut(*mut u64)) {
    let mut frame = head as *mut u64;
    unsafe {
        while !frame.is_null() {
            let len = *frame.add(1);
            for i in 0..(len & !FRAME_VISITED) as usize {
                f(frame.add(2 + i));
            }
            if frames == Frames::Fresh {
                if len & FRAME_VISITED != 0 {
                    return;
                }
                *frame.add(1) = len | FRAME_VISITED;
            }
            frame = *frame as *mut u64;
        }
    }
}

pub(crate) unsafe fn walk_proc_roots(p: &mut Process, frames: Frames, mut f: impl FnMut(*mut u64)) {
    unsafe {
        walk_frames(p.saved_roots, frames, &mut f);
        f(&mut p.saved_exc_class as *mut u64);
        f(&mut p.saved_exc_reason as *mut u64);
        if let Some(closure) = &mut p.pending_closure {
            f(closure.gc_slot());
        }
    }
    walk_proc_shared_roots(p, f);
}

pub(crate) fn walk_proc_shared_roots(p: &mut Process, mut f: impl FnMut(*mut u64)) {
    {
        let mut pd = p.pdict.lock();
        for slot in pd.gc_slots() {
            f(slot as *mut u64);
        }
    }
    if let Some(Some(info)) = &mut *p.queue_reply.lock() {
        f(info.messages.gc_slot());
    }
    let mut ls = p.lstate.lock();
    if let Some(reason) = &mut ls.pending_kill {
        f(reason.gc_slot());
    }
}

pub(crate) fn minor_collect(ctx: &mut ProcCtx) -> usize {
    ctx.error_site = None;
    let watched = unwatch_heap(ctx);
    let g = ctx.global;
    let used_before = g.old_used.load(Ordering::Relaxed);
    let allocated = (ctx.heap_top as usize - ctx.nursery_start as usize) / 8;
    let mut worklist: Vec<u64> = Vec::new();
    let mut old = g.old.lock();

    unsafe {
        walk_frames(ctx.roots_head, Frames::Fresh, |s| {
            *s = forward_minor(ctx, &mut old, *s, &mut worklist);
        });
        ctx.exc_class = forward_minor(ctx, &mut old, ctx.exc_class, &mut worklist);
        ctx.exc_reason = forward_minor(ctx, &mut old, ctx.exc_reason, &mut worklist);

        {
            let mut homed = std::mem::take(&mut ctx.homed);
            while let Some(id) = g.scheds[ctx.sched_id].newborn.pop() {
                homed.push(id);
            }
            let tab = g.procs.read();
            homed.retain(|&id| tab[id].is_some());
            for &id in &homed {
                let Some(cell) = tab[id] else { continue };
                let p = proc_mut(cell);
                if id != ctx.current {
                    if !p.dirty.swap(false, Ordering::AcqRel) {
                        continue;
                    }
                    walk_proc_roots(p, Frames::Fresh, |s| {
                        *s = forward_minor(ctx, &mut old, *s, &mut worklist);
                    });
                } else {
                    walk_proc_shared_roots(p, |s| {
                        *s = forward_minor(ctx, &mut old, *s, &mut worklist);
                    });
                }
                drain_ingress(p);
                for m in p.mailbox.gc_slots() {
                    *m = forward_minor(ctx, &mut old, *m, &mut worklist);
                }
            }
            drop(tab);
            ctx.homed = homed;
        }

        for (pa, is_cons) in std::mem::take(&mut ctx.fresh_reasons) {
            scan_fields(pa as *mut u64, is_cons, &mut |s| {
                *s = forward_minor(ctx, &mut old, *s, &mut worklist);
            });
        }

        while let Some(t) = worklist.pop() {
            let is_cons = t & TAG_MASK == TAG_CONS;
            let p = (t & !TAG_MASK) as *mut u64;
            scan_fields(p, is_cons, &mut |s| {
                *s = forward_minor(ctx, &mut old, *s, &mut worklist);
            });
        }
    }
    drop(old);

    if g.gc_poison {
        unsafe { poison(ctx.nursery_start, ctx.heap_top) };
    }
    ctx.heap_top = ctx.nursery_start;
    if watched {
        watch_heap(ctx);
    }
    if g.gc_verify {
        verify_after_minor(ctx);
    }
    let promoted = g.old_used.load(Ordering::Relaxed) - used_before;
    let counters = &g.scheds[ctx.sched_id].counters;
    let reclaimed = allocated.saturating_sub(promoted) as u64;
    counters.collections.fetch_add(1, Ordering::Relaxed);
    counters
        .words_reclaimed
        .fetch_add(reclaimed, Ordering::Relaxed);
    if g.gc_log {
        eprintln!(
            "mana: minor gc (sched {}), promoted {} words (nursery {}, old {} words)",
            ctx.sched_id,
            promoted,
            ctx.nursery_words,
            g.old_used.load(Ordering::Relaxed)
        );
    }
    promoted
}

pub(crate) unsafe fn scan_fields(p: *mut u64, is_cons: bool, f: &mut impl FnMut(*mut u64)) {
    unsafe {
        if is_cons {
            f(p);
            f(p.add(1));
            return;
        }
        let header = *p;
        match header & 0xff {
            KIND_TUPLE => {
                for i in 0..(header >> 8) as usize {
                    f(p.add(1 + i));
                }
            }
            KIND_FUN => {
                for i in 0..fun_captures(header) {
                    f(p.add(2 + i));
                }
            }
            KIND_MAP | KIND_MAP_TREE | KIND_MAP_NODE => {
                for i in 0..payload_words(header) {
                    f(p.add(1 + i));
                }
            }
            KIND_SUBBIN => f(p.add(1)),
            _ => {}
        }
    }
}

pub(crate) unsafe fn forward_minor(
    ctx: &ProcCtx,
    old: &mut OldSpace,
    t: u64,
    worklist: &mut Vec<u64>,
) -> u64 {
    if t == 0 {
        return 0;
    }
    match t & TAG_MASK {
        TAG_SMALL | TAG_ATOM | TAG_PID => t,
        _ if t == NIL => t,
        TAG_CONS => unsafe {
            let addr = t & !TAG_MASK;
            if !in_my_nursery(ctx, addr) {
                return t;
            }
            let p = addr as *mut u64;
            if p.add(2) > ctx.heap_top {
                gc_abort(
                    "minor collection",
                    addr,
                    *p,
                    "cons cell past the nursery top",
                );
            }
            if *p & TAG_MASK == TAG_FORWARD {
                return (*p & !TAG_MASK) | TAG_CONS;
            }
            let new = old.alloc(2, &ctx.global.old_used);
            *new = *p;
            *new.add(1) = *p.add(1);
            *p = new as u64 | TAG_FORWARD;
            let nt = new as u64 | TAG_CONS;
            worklist.push(nt);
            nt
        },
        TAG_BOXED => unsafe {
            if !in_my_nursery(ctx, t) {
                return t;
            }
            let p = t as *mut u64;
            if *p & TAG_MASK == TAG_FORWARD {
                return *p & !TAG_MASK;
            }
            let words = checked_words("minor collection", p, ctx.heap_top);
            let new = old.alloc(words, &ctx.global.old_used);
            std::ptr::copy_nonoverlapping(p, new, words);
            *p = new as u64 | TAG_FORWARD;
            let nt = new as u64;
            worklist.push(nt);
            nt
        },
        _ => gc_abort("minor collection", t, t, "invalid term tag"),
    }
}

pub(crate) fn park_if_stw(ctx: &mut ProcCtx) {
    let g = ctx.global;
    if !g.stw_flag.load(Ordering::Acquire) {
        return;
    }
    let mut stw = g.stw.lock();
    while stw.collecting {
        stw.parked += 1;
        g.stw_cv.notify_all();
        let gen = stw.gen;
        while stw.collecting && stw.gen == gen {
            g.stw_cv.wait(&mut stw);
        }
        stw.parked -= 1;
    }
}

/// Only a major collection frees the old space and the retired blocks.
fn is_full(g: &Global) -> bool {
    g.old_used.load(Ordering::Relaxed) + retired_words() > g.old_limit.load(Ordering::Relaxed)
}

pub(crate) fn major_collect_if_full(ctx: &mut ProcCtx) {
    if is_full(ctx.global) {
        stw_major(ctx);
    }
}

/// Makes the process yield soon if a collection is due. A loop that replaces
/// the rows of a table does not allocate from the nursery, so without this call
/// it collects only at the end of its time slice.
pub(crate) fn yield_if_full(ctx: &mut ProcCtx) {
    if is_full(ctx.global) {
        ctx.reductions = ctx.reductions.min(0);
    }
}

fn stw_major(ctx: &mut ProcCtx) {
    let g = ctx.global;
    {
        let mut stw = g.stw.lock();
        if stw.collecting {
            drop(stw);
            park_if_stw(ctx);
            return;
        }
        stw.collecting = true;
    }
    // The other schedulers still run while this one sorts the blocks.
    let mut suspects = Suspects::take();
    {
        let mut stw = g.stw.lock();
        g.stw_flag.store(true, Ordering::Release);
        for id in 0..g.n_scheds {
            if id != ctx.sched_id {
                wake_sched(g, id);
            }
        }
        while stw.parked < g.n_scheds - 1 {
            g.stw_cv.wait(&mut stw);
        }
    }

    major_collect_stw(ctx, &mut suspects);
    let garbage = suspects.split();

    let mut stw = g.stw.lock();
    stw.collecting = false;
    g.stw_flag.store(false, Ordering::Release);
    stw.gen += 1;
    g.stw_cv.notify_all();
    drop(stw);
    garbage.free(g.gc_poison);
}

/// The context of a scheduler while `ctx` has stopped the others. None is a
/// scheduler that has not started. A second reference to `ctx` itself would be
/// undefined behaviour, so this lends `ctx` for its own id.
pub(crate) fn stopped_ctx(ctx: &mut ProcCtx, id: usize) -> Option<&mut ProcCtx> {
    if id == ctx.sched_id {
        return Some(ctx);
    }
    let other = ctx.global.scheds[id].ctx_addr.load(Ordering::Acquire) as *mut ProcCtx;
    unsafe { other.as_mut() }
}

fn major_collect_stw(ctx: &mut ProcCtx, suspects: &mut Suspects) {
    let g = ctx.global;
    let used_before = g.old_used.load(Ordering::Relaxed);

    for id in 0..g.n_scheds {
        if let Some(octx) = stopped_ctx(ctx, id) {
            minor_collect(octx);
        }
    }

    let mut old = g.old.lock();
    let live_bound = g.old_used.load(Ordering::Relaxed);
    let to_words = usize::max(live_bound, OLD_CHUNK_WORDS);
    let to_space = alloc_space(to_words);
    let mut top = to_space;
    let mut worklist: Vec<u64> = Vec::new();
    let from: Vec<(usize, usize)> = old
        .chunks
        .iter()
        .map(|c| (c.start as usize, c.top as usize))
        .collect();
    let from = &from[..];

    let mut running: Vec<usize> = Vec::new();

    unsafe {
        for id in 0..g.n_scheds {
            let Some(octx) = stopped_ctx(ctx, id) else {
                continue;
            };
            if octx.current != usize::MAX {
                running.push(octx.current);
            }
            walk_frames(octx.roots_head, Frames::All, |s| {
                *s = forward_major(*s, from, &mut top, &mut worklist, suspects);
            });
            octx.exc_class = forward_major(octx.exc_class, from, &mut top, &mut worklist, suspects);
            octx.error_site = None;
            octx.exc_reason =
                forward_major(octx.exc_reason, from, &mut top, &mut worklist, suspects);
        }
        {
            let tab = g.procs.read();
            for (id, slot) in tab.iter().enumerate() {
                let Some(cell) = slot else { continue };
                let p = proc_mut(cell);
                if !running.contains(&id) {
                    walk_proc_roots(p, Frames::All, |s| {
                        *s = forward_major(*s, from, &mut top, &mut worklist, suspects);
                    });
                } else {
                    walk_proc_shared_roots(p, |s| {
                        *s = forward_major(*s, from, &mut top, &mut worklist, suspects);
                    });
                }
                drain_ingress(p);
                for m in p.mailbox.gc_slots() {
                    *m = forward_major(*m, from, &mut top, &mut worklist, suspects);
                }
            }
        }
        while let Some(t) = worklist.pop() {
            let is_cons = t & TAG_MASK == TAG_CONS;
            let p = (t & !TAG_MASK) as *mut u64;
            scan_fields(p, is_cons, &mut |s| {
                *s = forward_major(*s, from, &mut top, &mut worklist, suspects);
            });
        }
        for chunk in old.chunks.iter() {
            if g.gc_poison {
                poison(chunk.start, chunk.top);
            }
            free_space(chunk.start, chunk.words);
        }
    }

    suspects.mark_pinned(g);

    let live = (top as usize - to_space as usize) / 8;
    old.chunks = vec![Chunk {
        start: to_space,
        top,
        end: unsafe { to_space.add(to_words) },
        words: to_words,
    }];
    g.old_used.store(live, Ordering::Relaxed);
    g.old_limit.store(
        usize::max(4 * (live + suspects.words_in_use), OLD_LIMIT_INIT),
        Ordering::Relaxed,
    );
    if g.gc_verify {
        verify_after_major(ctx, &old, suspects);
    }
    if g.gc_log {
        eprintln!(
            "mana: major gc, {} -> {} live words, {} retired words in use (limit {})",
            used_before,
            live,
            suspects.words_in_use,
            g.old_limit.load(Ordering::Relaxed)
        );
    }
}

pub(crate) unsafe fn forward_major(
    t: u64,
    from: &[(usize, usize)],
    top: &mut *mut u64,
    worklist: &mut Vec<u64>,
    suspects: &mut Suspects,
) -> u64 {
    if t == 0 {
        return 0;
    }
    let from_end = |p: u64| {
        let a = p as usize;
        from.iter()
            .find(|&&(s, e)| a >= s && a < e)
            .map(|&(_, e)| e as *const u64)
    };
    match t & TAG_MASK {
        TAG_SMALL | TAG_ATOM | TAG_PID => t,
        _ if t == NIL => t,
        TAG_CONS => unsafe {
            let p = (t & !TAG_MASK) as *mut u64;
            let Some(end) = from_end(p as u64) else {
                suspects.mark(p as u64);
                return t;
            };
            if p.add(2) > end as *mut u64 {
                gc_abort(
                    "major collection",
                    p as u64,
                    *p,
                    "cons cell past the end of its chunk",
                );
            }
            if *p & TAG_MASK == TAG_FORWARD {
                return (*p & !TAG_MASK) | TAG_CONS;
            }
            let new = *top;
            *new = *p;
            *new.add(1) = *p.add(1);
            *top = top.add(2);
            *p = new as u64 | TAG_FORWARD;
            let nt = new as u64 | TAG_CONS;
            worklist.push(nt);
            nt
        },
        TAG_BOXED => unsafe {
            let p = t as *mut u64;
            let Some(end) = from_end(p as u64) else {
                suspects.mark(p as u64);
                return t;
            };
            if *p & TAG_MASK == TAG_FORWARD {
                return *p & !TAG_MASK;
            }
            let words = checked_words("major collection", p, end);
            let new = *top;
            std::ptr::copy_nonoverlapping(p, new, words);
            *top = top.add(words);
            *p = new as u64 | TAG_FORWARD;
            let nt = new as u64;
            worklist.push(nt);
            nt
        },
        _ => gc_abort("major collection", t, t, "invalid term tag"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn poison_is_never_a_valid_term_or_header() {
        assert_eq!(POISON & TAG_MASK, EXC_SENTINEL);
        assert!(!valid_kind(POISON));
    }

    #[test]
    fn forward_tag_is_not_a_kind() {
        assert!(!valid_kind(TAG_FORWARD));
        for k in [
            KIND_TUPLE,
            KIND_FLOAT,
            KIND_FUN,
            KIND_BIGNUM,
            KIND_MAP,
            KIND_MAP_TREE,
            KIND_MAP_NODE,
            KIND_BIN,
            KIND_SUBBIN,
        ] {
            assert!(valid_kind(k));
        }
    }

    /// Calls a runtime function whose first allocation collects.
    fn collecting<T>(ctx: &mut ProcCtx, call: impl FnOnce(&mut ProcCtx) -> T) -> T {
        ctx.heap_top = ctx.heap_end;
        call(ctx)
    }

    /// These functions write their root frames by hand. The collector writes to a
    /// frame, so its pointer must be mutable. `make test-miri` finds a pointer that
    /// is not.
    #[test]
    fn frames_without_roots_follow_their_terms() {
        let ctx = unsafe { &mut *mana_rt_init() };
        let bytes = |t: u64| unsafe { bin_bytes_unguarded(t) }.to_vec();
        let small = |n: i64| small_of(n);
        let long = [7u8; 100];

        let bin = bytes_to_new_bin(ctx, &long);
        let part = collecting(ctx, |ctx| mana_rt_bin_slice(ctx, bin, 1, 4));
        assert_eq!(bytes(part), long[1..5]);

        let bin = bytes_to_new_bin(ctx, &long);
        let part = collecting(ctx, |ctx| mana_rt_bin_slice(ctx, bin, 1, 90));
        assert_eq!(bytes(part), long[1..91]);

        let bin = bytes_to_new_bin(ctx, b"abcd");
        let pair = collecting(ctx, |ctx| mana_rt_split_binary(ctx, bin, small(1)));
        let halves: Vec<Vec<u8>> = tuple_elems(pair)
            .unwrap()
            .iter()
            .map(|&t| bytes(t))
            .collect();
        assert_eq!(halves, [&b"a"[..], b"bcd"]);

        let bin = bytes_to_new_bin(ctx, b"ab");
        let list = collecting(ctx, |ctx| mana_rt_binary_to_list(ctx, bin));
        let tuple = collecting(ctx, |ctx| mana_rt_list_to_tuple(ctx, list));
        let list = collecting(ctx, |ctx| mana_rt_tuple_to_list(ctx, tuple));
        let list = collecting(ctx, |ctx| mana_rt_append(ctx, list, list));
        let tuple = collecting(ctx, |ctx| mana_rt_list_to_tuple(ctx, list));
        let bin = bytes_to_new_bin(ctx, b"new");
        let tuple = collecting(ctx, |ctx| mana_rt_setelement(ctx, small(1), tuple, bin));
        let fields = tuple_elems(tuple).unwrap();
        assert_eq!(bytes(fields[0]), b"new");
        assert_eq!(&fields[1..], [b'b', b'a', b'b'].map(|b| small(b as i64)));
    }
}
