//! The only constructors of a term that old space or another process can hold.

use super::*;

/// An old, eternal, or immediate term. There is no remembered set: a minor
/// collection does not see a young term in old space or in another process.
/// This is not a GC root. A major collection moves old terms.
#[derive(Clone, Copy)]
pub(crate) struct Promoted(u64);

/// A term that no collection moves or frees. A queue that the collector does
/// not scan can hold it.
#[derive(Clone, Copy)]
pub(crate) struct Eternal(u64);

impl Promoted {
    /// Panics if `t` is a pointer to a cons cell or to a boxed object.
    pub(crate) fn immediate(t: u64) -> Promoted {
        assert!(is_immediate(t), "not an immediate term: {t:#x}");
        Promoted(t)
    }

    pub(crate) fn term(self) -> u64 {
        self.0
    }

    /// The collector forwards the term through this pointer.
    pub(crate) fn gc_slot(&mut self) -> *mut u64 {
        &mut self.0
    }
}

impl Eternal {
    pub(crate) fn term(self) -> u64 {
        self.0
    }
}

impl From<Eternal> for Promoted {
    fn from(t: Eternal) -> Promoted {
        Promoted(t.0)
    }
}

pub(crate) fn is_immediate(t: u64) -> bool {
    matches!(t & TAG_MASK, TAG_SMALL | TAG_ATOM | TAG_PID) || t == NIL
}

/// Copies the young parts of `t` to the old space. It never collects.
///
/// `t` can reach a fresh eternal term. Another scheduler must not read a young
/// field of it, so this call promotes the fields of every fresh eternal term.
pub(crate) fn promote_term(ctx: &mut ProcCtx, t: u64) -> Promoted {
    if is_immediate(t) {
        return Promoted(t);
    }
    let mut scan = std::mem::take(&mut ctx.fresh_eternals);
    if scan.is_empty() && !term_in_nursery(ctx, t) {
        return Promoted(t);
    }
    let global = ctx.global;
    let mut old = global.old.lock();
    let mut move_young = |s: *mut u64, scan: &mut Vec<(usize, bool)>| unsafe {
        if term_in_nursery(ctx, *s) {
            *s = promote_copy(ctx, &mut old, *s);
            scan.push(((*s & !TAG_MASK) as usize, *s & TAG_MASK == TAG_CONS));
        }
    };
    let mut root = t;
    move_young(&mut root, &mut scan);
    while let Some((p, is_cons)) = scan.pop() {
        unsafe { scan_fields(p as *mut u64, is_cons, &mut |s| move_young(s, &mut scan)) };
    }
    Promoted(root)
}

fn promote_copy(ctx: &ProcCtx, old: &mut OldSpace, t: u64) -> u64 {
    let g = ctx.global;
    unsafe {
        match t & TAG_MASK {
            TAG_CONS => {
                let p = (t & !TAG_MASK) as *const u64;
                let new = old.alloc(2, &g.old_used);
                *new = *p;
                *new.add(1) = *p.add(1);
                new as u64 | TAG_CONS
            }
            TAG_BOXED => {
                let p = t as *const u64;
                let words = 1 + payload_words(*p);
                let new = old.alloc(words, &g.old_used);
                std::ptr::copy_nonoverlapping(p, new, words);
                new as u64
            }
            _ => t,
        }
    }
}

pub(crate) fn alloc_shared(ctx: &mut ProcCtx, words: usize) -> *mut u64 {
    let g = ctx.global;
    let mut old = g.old.lock();
    old.alloc(words, &g.old_used)
}

pub(crate) fn shared_tuple(ctx: &mut ProcCtx, items: &[Promoted]) -> Promoted {
    let p = alloc_shared(ctx, 1 + items.len());
    unsafe {
        *p = ((items.len() as u64) << 8) | KIND_TUPLE;
        for (i, v) in items.iter().enumerate() {
            *p.add(1 + i) = v.0;
        }
    }
    Promoted(p as u64)
}

pub(crate) fn shared_list(ctx: &mut ProcCtx, items: &[Promoted]) -> Promoted {
    let mut tail = NIL;
    for item in items.iter().rev() {
        let cell = alloc_shared(ctx, 2);
        unsafe {
            *cell = item.0;
            *cell.add(1) = tail;
        }
        tail = cell as u64 | TAG_CONS;
    }
    Promoted(tail)
}

/// A map with atom keys, which are in term order.
pub(crate) fn shared_atom_map(ctx: &mut ProcCtx, pairs: &[(&[u8], Promoted)]) -> Promoted {
    let n = pairs.len();
    let p = alloc_shared(ctx, 1 + 2 * n);
    debug_assert!(pairs.is_sorted_by_key(|(k, _)| *k));
    unsafe {
        *p = ((n as u64) << 8) | KIND_MAP;
        for (i, (k, v)) in pairs.iter().enumerate() {
            *p.add(1 + i) = atom_intern(k);
            *p.add(1 + n + i) = v.0;
        }
    }
    Promoted(p as u64)
}

pub(crate) fn shared_bin(ctx: &mut ProcCtx, bytes: &[u8]) -> Promoted {
    let words = 1 + bytes.len().div_ceil(8);
    let p = alloc_shared(ctx, words);
    unsafe {
        *p = ((bytes.len() as u64) << 8) | KIND_BIN;
        if words > 1 {
            *p.add(words - 1) = 0;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p.add(1) as *mut u8, bytes.len());
    }
    Promoted(p as u64)
}

pub(crate) fn shared_byte_list(ctx: &mut ProcCtx, bytes: &[u8]) -> Promoted {
    let mut tail = NIL;
    for &b in bytes.iter().rev() {
        let cell = alloc_shared(ctx, 2);
        unsafe {
            *cell = ((b as u64) << 3) | TAG_SMALL;
            *cell.add(1) = tail;
        }
        tail = cell as u64 | TAG_CONS;
    }
    Promoted(tail)
}

pub(crate) fn eternal_deep_copy(t: u64) -> Eternal {
    Eternal(eternal_copy(t))
}

fn eternal_copy(t: u64) -> u64 {
    match t & TAG_MASK {
        TAG_CONS => {
            // A loop, because a long list would overflow the stack.
            let mut head = 0;
            let mut link: *mut u64 = &mut head;
            let mut cur = t;
            while cur & TAG_MASK == TAG_CONS {
                let p = (cur & !TAG_MASK) as *const u64;
                let np = alloc_space(2);
                unsafe {
                    *np = eternal_copy(*p);
                    *link = np as u64 | TAG_CONS;
                    link = np.add(1);
                    cur = *p.add(1);
                }
            }
            unsafe { *link = eternal_copy(cur) };
            head
        }
        TAG_BOXED if t != 0 => {
            let p = t as *const u64;
            let header = unsafe { *p };
            if header & 0xff == KIND_SUBBIN {
                let bytes = unsafe { bin_bytes_unguarded(t) };
                let bwords = 1 + bytes.len().div_ceil(8);
                let bp = alloc_space(bwords);
                unsafe {
                    *bp = ((bytes.len() as u64) << 8) | KIND_BIN;
                    if bytes.len() % 8 != 0 {
                        *bp.add(bwords - 1) = 0;
                    }
                    std::ptr::copy_nonoverlapping(
                        bytes.as_ptr(),
                        bp.add(1) as *mut u8,
                        bytes.len(),
                    );
                }
                return bp as u64;
            }
            let words = 1 + payload_words(header);
            let np = alloc_space(words);
            unsafe {
                *np = header;
                match header & 0xff {
                    KIND_FLOAT | KIND_BIN | KIND_BIGNUM => {
                        std::ptr::copy_nonoverlapping(p.add(1), np.add(1), words - 1);
                    }
                    KIND_FUN => {
                        *np.add(1) = *p.add(1);
                        for i in 2..words {
                            *np.add(i) = eternal_copy(*p.add(i));
                        }
                    }
                    _ => {
                        for i in 1..words {
                            *np.add(i) = eternal_copy(*p.add(i));
                        }
                    }
                }
            }
            np as u64
        }
        _ => t,
    }
}
