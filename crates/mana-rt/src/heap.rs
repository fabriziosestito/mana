//! The safe interface to the heap of a process. A term that is held across an
//! allocation without a root is a compile error.
//!
//! * A [`Term`] is a raw term. It borrows the [`Heap`] that it comes from.
//! * A [`Root`] is a slot that the collector updates. It borrows nothing.
//! * Every method that can collect takes `&mut Heap`, so no [`Term`] outlives the
//!   call. It gets and returns a [`Root`].
//! * Every method that takes `&Heap` never collects and never suspends the process,
//!   also not in a function that it calls. It can allocate in the old space.
//!
//! A runtime function gets a [`Ctx`] and its terms as [`Arg`]. The only thing that
//! safe code can do with them is [`Heap::enter`], which roots the terms. It returns
//! a [`Ret`], and [`Heap::ret`] consumes the heap.
//!
//! `ets.rs`, `match_spec.rs`, `etf.rs`, and `decode_packet.rs` have no other access
//! to terms. A test below checks that. A function that works on raw words, such as
//! `bin_parts`, needs a wrapper here.
//!
//! This function roots the head of the list before the allocation:
//!
//! ```no_run
//! use mana_rt::heap::{Heap, Root};
//!
//! fn tag_head(heap: &mut Heap, list: Root) -> Root {
//!     let (head, _) = heap.get(list).as_cons().unwrap();
//!     let head = heap.root(head);
//!     let name = heap.binary(b"head");
//!     heap.tuple(&[name.into(), head.into()])
//! }
//! ```
//!
//! Without the root, the collection that the binary starts would move the term away
//! from `head`:
//!
//! ```compile_fail,E0502
//! use mana_rt::heap::{Heap, Root};
//!
//! fn tag_head(heap: &mut Heap, list: Root) -> Root {
//!     let (head, _) = heap.get(list).as_cons().unwrap();
//!     let name = heap.binary(b"head");
//!     let head = heap.root(head);
//!     heap.tuple(&[name.into(), head.into()])
//! }
//! ```
//!
//! The same holds for the bytes of a binary:
//!
//! ```no_run
//! use mana_rt::heap::{Heap, Root};
//!
//! fn copy(heap: &mut Heap, bin: Root) -> Root {
//!     let bytes = heap.get(bin).as_bytes().unwrap().to_vec();
//!     heap.binary(&bytes)
//! }
//! ```
//!
//! ```compile_fail,E0502
//! use mana_rt::heap::{Heap, Root};
//!
//! fn copy(heap: &mut Heap, bin: Root) -> Root {
//!     let bytes = heap.get(bin).as_bytes().unwrap();
//!     heap.binary(&bytes)
//! }
//! ```

use std::cell::UnsafeCell;
use std::cmp::Ordering as Order;
use std::marker::PhantomData;
use std::ops::Range;
use std::ptr::NonNull;

use smallvec::SmallVec;

use super::*;

/// A term that no collection moves or frees during `'h`. A `Term<'static>` is an
/// immediate term.
#[repr(transparent)]
#[derive(Clone, Copy)]
pub struct Term<'h>(u64, PhantomData<&'h ()>);

/// What a term is, with the parts of it.
pub enum View<'h> {
    Small(i64),
    /// The sign and the limbs.
    Big(bool, &'h [u64]),
    Float(f64),
    Atom(&'static [u8]),
    Nil,
    Cons(Term<'h>, Term<'h>),
    Tuple(&'h [Term<'h>]),
    Map(Map<'h>),
    Binary(&'h [u8]),
    /// The arity.
    Fun(u8),
    /// The number of the process.
    Pid(u64),
    Reference(Term<'static>),
}

/// A map. One with many keys is a tree, so it has no list of its keys.
#[derive(Clone, Copy)]
pub struct Map<'h>(MapRef, PhantomData<&'h ()>);

impl<'h> Map<'h> {
    pub fn size(self) -> usize {
        self.0.size()
    }

    pub fn get(self, key: Term) -> Option<Term<'h>> {
        Some(Term(self.0.get(key.0)?, PhantomData))
    }

    /// The pairs in the order of `maps:to_list/1`.
    pub fn pairs(self) -> impl Iterator<Item = (Term<'h>, Term<'h>)> {
        let pairs = self.0.entries(SlotOrder::Down);
        pairs.map(|(key, value)| (Term(key, PhantomData), Term(value, PhantomData)))
    }

    /// The keys and the values, unless the map is a tree.
    pub fn as_flat(self) -> Option<(&'h [Term<'h>], &'h [Term<'h>])> {
        match self.0 {
            MapRef::Flat(p, n) => unsafe {
                Some((Term::fields(p.add(1), n), Term::fields(p.add(1 + n), n)))
            },
            MapRef::Tree(_) => None,
        }
    }
}

impl<'h> Term<'h> {
    /// # Safety
    /// `t` is a term, and nothing collects during `'h`. For `'static` it is an
    /// immediate term.
    pub unsafe fn from_raw(t: u64) -> Term<'h> {
        Term(t, PhantomData)
    }

    /// The word, for a function that does not use this interface.
    ///
    /// # Safety
    /// The caller must not use the word after the next point that can collect.
    pub unsafe fn raw(self) -> u64 {
        self.0
    }

    /// # Safety
    /// `p` points to `n` terms of an object that this term reaches.
    unsafe fn fields(p: *const u64, n: usize) -> &'h [Term<'h>] {
        unsafe { std::slice::from_raw_parts(p.cast(), n) }
    }

    #[inline(always)]
    pub fn view(self) -> View<'h> {
        let t = self.0;
        match t & TAG_MASK {
            TAG_SMALL => View::Small(t as i64 >> 3),
            TAG_ATOM => View::Atom(atom_bytes(t)),
            TAG_CONS => {
                let (head, tail) = self.as_cons().expect("a cons cell");
                View::Cons(head, tail)
            }
            TAG_PID if t & 0xF == PID_TAG4 => View::Pid(t >> 4),
            TAG_PID => View::Reference(Term(t, PhantomData)),
            TAG_BOXED => self.view_object(),
            _ if t == NIL => View::Nil,
            _ => unreachable!("not a term: {t:#x}"),
        }
    }

    #[inline(always)]
    fn view_object(self) -> View<'h> {
        let p = self.0 as *const u64;
        let header = unsafe { *p };
        match header & 0xff {
            KIND_TUPLE => View::Tuple(unsafe { Term::fields(p.add(1), payload_words(header)) }),
            KIND_FLOAT => View::Float(f64::from_bits(unsafe { *p.add(1) })),
            KIND_BIGNUM => {
                let (negative, limbs) = bignum_parts(self.0).expect("a bignum");
                View::Big(negative, limbs)
            }
            KIND_MAP | KIND_MAP_TREE => View::Map(self.as_map().expect("a map")),
            KIND_BIN | KIND_SUBBIN => View::Binary(self.as_bytes().expect("a binary")),
            KIND_FUN => View::Fun((header >> 8) as u8),
            kind => unreachable!("heap object of kind {kind}"),
        }
    }

    /// Whether both are the same word. Equal terms can be different words, unless
    /// one of them is immediate.
    pub fn is(self, other: Term) -> bool {
        self.0 == other.0
    }

    pub fn eq_exact(self, other: Term) -> bool {
        mana_rt_eq_exact(self.0, other.0) == 1
    }

    /// The operator `==`.
    pub fn equal(self, other: Term) -> bool {
        mana_rt_equal(self.0, other.0) == 1
    }

    /// The order of the keys of a map.
    pub fn compare_keys(self, other: Term) -> Order {
        map_key_cmp(self.0, other.0)
    }

    /// The order of terms. With `exact`, 1 and 1.0 are different.
    pub fn compare(self, other: Term, exact: bool) -> Order {
        compare_terms(self.0, other.0, exact)
    }

    /// An atom, a small integer, a pid, a reference, or `[]`. It is valid forever.
    pub fn as_immediate(self) -> Option<Term<'static>> {
        is_immediate(self.0).then_some(Term(self.0, PhantomData))
    }

    pub fn is_nil(self) -> bool {
        self.0 == NIL
    }

    pub fn as_small(self) -> Option<i64> {
        small_int(self.0)
    }

    /// A small integer that is not negative.
    pub fn as_size(self) -> Option<usize> {
        usize::try_from(self.as_small()?).ok()
    }

    pub fn is_integer(self) -> bool {
        is_int_term(self.0)
    }

    pub fn is_float(self) -> bool {
        self.is_number() && !self.is_integer()
    }

    pub fn is_number(self) -> bool {
        type_rank(self.0) == 0
    }

    /// The name of an atom.
    pub fn as_atom(self) -> Option<&'static [u8]> {
        (self.0 & TAG_MASK == TAG_ATOM).then(|| atom_bytes(self.0))
    }

    pub fn as_bool(self) -> Option<bool> {
        as_bool(self.0)
    }

    pub fn as_pid(self) -> Option<usize> {
        pid_id(self.0)
    }

    pub fn is_reference(self) -> bool {
        self.0 & 0xF == REF_TAG4
    }

    pub fn is_port(self) -> bool {
        port_id(self.0).is_some()
    }

    #[inline]
    pub fn as_cons(self) -> Option<(Term<'h>, Term<'h>)> {
        let cell = (self.0 & TAG_MASK == TAG_CONS).then_some((self.0 & !TAG_MASK) as *const u64)?;
        unsafe { Some((Term::from_raw(*cell), Term::from_raw(*cell.add(1)))) }
    }

    /// The elements of a proper list.
    pub fn as_list(self) -> Option<Vec<Term<'h>>> {
        let mut items = Vec::new();
        let mut rest = self;
        while let Some((head, tail)) = rest.as_cons() {
            items.push(head);
            rest = tail;
        }
        rest.is_nil().then_some(items)
    }

    /// The length of a proper list.
    pub fn list_len(self) -> Option<usize> {
        proper_list_len(self.0, usize::MAX)
    }

    pub fn as_tuple(self) -> Option<&'h [Term<'h>]> {
        let fields = tuple_elems(self.0)?;
        Some(unsafe { Term::fields(fields.as_ptr(), fields.len()) })
    }

    /// The name and the value of a `{Name, Value}` option.
    pub fn as_option(self) -> Option<(&'static [u8], Term<'h>)> {
        match self.as_tuple()? {
            &[name, value] => Some((name.as_atom()?, value)),
            _ => None,
        }
    }

    #[inline]
    pub fn as_map(self) -> Option<Map<'h>> {
        Some(Map(MapRef::of(self.0)?, PhantomData))
    }

    pub fn as_bytes(self) -> Option<&'h [u8]> {
        let (p, n) = bin_parts(self.0)?;
        Some(unsafe { std::slice::from_raw_parts(p, n) })
    }

    pub fn fun_arity(self) -> Option<usize> {
        fun_arity(self.0)
    }

    /// The module and the name of a `fun M:F/A`.
    pub fn external_fun(self) -> Option<(Term<'static>, Term<'static>)> {
        self.fun_arity()?;
        let (module, name) = external_fun(self.0)?;
        Some((Term(module, PhantomData), Term(name, PhantomData)))
    }

    /// The node of a pid, a reference, or a port.
    pub fn node(self) -> Option<Term<'static>> {
        let has_node = self.as_pid().is_some() || self.is_reference();
        (has_node || sock_resolve(self.0).is_some()).then(Term::this_node)
    }

    /// The portable hash of `erlang:phash2/1`.
    pub(crate) fn hash(self) -> u32 {
        phash2_term(self.0)
    }
}

impl Term<'static> {
    pub const NIL: Term<'static> = Term(NIL, PhantomData);

    /// The reference with this word. Panics if the word is another term, which could
    /// be a pointer.
    pub fn reference(t: u64) -> Term<'static> {
        let t = Term(t, PhantomData);
        assert!(t.is_reference(), "not a reference: {:#x}", t.0);
        t
    }

    /// The word of an immediate term.
    pub fn word(self) -> u64 {
        self.0
    }

    pub fn atom(name: &[u8]) -> Term<'static> {
        Term(atom_intern(name), PhantomData)
    }

    pub fn bool(value: bool) -> Term<'static> {
        Term(bool_term(value), PhantomData)
    }

    /// The integer must have at most 61 bits.
    pub fn small(value: i64) -> Term<'static> {
        Term(small_of(value), PhantomData)
    }

    pub fn size(value: usize) -> Term<'static> {
        Term::small(value as i64)
    }

    pub fn pid(id: usize) -> Term<'static> {
        Term(make_pid(id), PhantomData)
    }

    pub fn new_reference() -> Term<'static> {
        Term(make_ref_term(), PhantomData)
    }

    pub fn this_node() -> Term<'static> {
        Term(node_name(), PhantomData)
    }
}

/// An argument of a runtime function, before [`Heap::enter`] roots it. It has the
/// ABI of a term.
#[repr(transparent)]
pub struct Arg(u64);

impl Arg {
    /// # Safety
    /// `t` is a term, or 0 for a missing argument. The caller must not allocate
    /// before the call that takes the argument.
    pub unsafe fn from_raw(t: u64) -> Arg {
        Arg(t)
    }

    /// Whether the caller left the argument out.
    pub fn is_missing(&self) -> bool {
        self.0 == 0
    }
}

/// The result of a runtime function: a term, or the sentinel after a raise. It has
/// the ABI of a term.
#[must_use]
#[repr(transparent)]
pub struct Ret<'c>(u64, PhantomData<&'c ()>);

impl Ret<'_> {
    /// # Safety
    /// The caller must not use the word after the next point that can collect.
    pub unsafe fn raw(self) -> u64 {
        self.0
    }
}

impl From<Term<'static>> for Ret<'static> {
    fn from(t: Term<'static>) -> Ret<'static> {
        Ret(t.0, PhantomData)
    }
}

/// The process context in a runtime function. It has the ABI of a pointer.
#[repr(transparent)]
pub struct Ctx<'c>(NonNull<ProcCtx>, PhantomData<&'c mut ProcCtx>);

impl<'c> From<&'c mut ProcCtx> for Ctx<'c> {
    fn from(ctx: &'c mut ProcCtx) -> Ctx<'c> {
        Ctx(ctx.into(), PhantomData)
    }
}

/// The place of a term in the root frame of a [`Heap`]. It is valid until a method
/// that takes an older [`Mark`] removes it. After that it names a later root, or
/// none.
#[derive(Clone, Copy)]
pub struct Root(usize);

/// The roots that are newer than a call of [`Heap::mark`].
#[derive(Clone, Copy)]
pub struct Mark(usize);

impl Mark {
    /// Root number `i` after the mark, from 0 on.
    pub fn root(self, i: usize) -> Root {
        Root(self.0 + i)
    }

    /// The mark behind the first `n` roots.
    pub fn after(self, n: usize) -> Mark {
        Mark(self.0 + n)
    }
}

/// A field of a new object.
#[derive(Clone, Copy)]
pub enum Field {
    Root(Root),
    Immediate(Term<'static>),
}

impl From<Root> for Field {
    fn from(root: Root) -> Field {
        Field::Root(root)
    }
}

impl From<Term<'static>> for Field {
    fn from(t: Term<'static>) -> Field {
        Field::Immediate(t)
    }
}

/// A term that another process can hold. It is not a root, because a major
/// collection moves the old space.
#[derive(Clone, Copy)]
pub(crate) struct Shared<'h>(Promoted, PhantomData<&'h ()>);

impl<'h> Shared<'h> {
    pub(crate) fn of_block(block: &Block, _hold: &'h impl Hold) -> Shared<'h> {
        Shared(block.into(), PhantomData)
    }

    pub(crate) fn as_term(self) -> Term<'h> {
        Term(self.0.term(), PhantomData)
    }
}

impl From<Term<'static>> for Shared<'static> {
    fn from(t: Term<'static>) -> Shared<'static> {
        Shared(Promoted::immediate(t.0), PhantomData)
    }
}

/// A borrow of it keeps every block that now has an owner.
///
/// # Safety
/// No collection frees such a block while the value is borrowed.
pub(crate) unsafe trait Hold {}

/// Only a major collection frees a block, and it waits for this scheduler, which
/// stops only in a method that takes `&mut Heap`.
unsafe impl Hold for Heap<'_> {}

/// The two words before the slots: the next frame and the number of slots.
const FRAME_HEADER: usize = 2;

/// The largest number of cells that one allocation of a list takes. A list of any
/// length then fits in the nursery.
const CELLS_AT_ONCE: usize = 64;

/// The words of a frame that needs no allocation of its own.
const FRAME_WORDS: usize = FRAME_HEADER + 10;

/// The nursery of the running process, and a root frame.
///
/// The frame is in the chain of the process only during a call that can collect.
/// So the heap can move, and a root costs one store.
pub struct Heap<'c> {
    /// Not a reference, because methods that take `&self` raise and promote. No
    /// reference to the context leaves this module.
    ctx: NonNull<ProcCtx>,
    /// No reference to a slot leaves this module, because a new root can move them.
    frame: UnsafeCell<SmallVec<[u64; FRAME_WORDS]>>,
    call: PhantomData<&'c mut ProcCtx>,
}

/// Takes the frame of a heap out of the chain, also after a panic.
struct Link {
    ctx: NonNull<ProcCtx>,
    outer: u64,
}

impl Drop for Link {
    fn drop(&mut self) {
        unsafe { (*self.ctx.as_ptr()).roots_head = self.outer };
    }
}

impl<'c> Heap<'c> {
    /// Roots the arguments of a runtime function. A missing argument becomes `[]`.
    #[inline]
    pub fn enter<const N: usize>(ctx: Ctx<'c>, args: [Arg; N]) -> (Heap<'c>, [Root; N]) {
        const { assert!(FRAME_HEADER + N <= FRAME_WORDS) };
        let heap = Heap {
            ctx: ctx.0,
            frame: UnsafeCell::new(SmallVec::new()),
            call: PhantomData,
        };
        let frame = heap.frame();
        unsafe {
            let first = frame.as_mut_ptr();
            // `linked` fills the header.
            first.write(0);
            first.add(1).write(0);
            for (i, Arg(t)) in args.into_iter().enumerate() {
                first
                    .add(FRAME_HEADER + i)
                    .write(if t == 0 { NIL } else { t });
            }
            frame.set_len(FRAME_HEADER + N);
        }
        (heap, std::array::from_fn(Root))
    }

    /// Ends the use of the heap, so the term is valid for the rest of the call.
    pub fn ret(self, root: Root) -> Ret<'c> {
        Ret(self.get(root).0, PhantomData)
    }

    #[inline]
    fn slots(&self) -> &[u64] {
        unsafe { &(&*self.frame.get())[FRAME_HEADER..] }
    }

    #[allow(clippy::mut_from_ref)]
    fn frame(&self) -> &mut SmallVec<[u64; FRAME_WORDS]> {
        unsafe { &mut *self.frame.get() }
    }

    /// The function must not collect.
    #[allow(clippy::mut_from_ref)]
    fn ctx(&self) -> &mut ProcCtx {
        unsafe { &mut *self.ctx.as_ptr() }
    }

    #[inline]
    pub fn get(&self, root: Root) -> Term<'_> {
        Term(self.slots()[root.0], PhantomData)
    }

    #[inline]
    pub fn root(&self, t: Term) -> Root {
        let frame = self.frame();
        frame.push(t.0);
        Root(frame.len() - FRAME_HEADER - 1)
    }

    #[inline]
    pub fn set(&self, root: Root, t: Term) {
        self.frame()[FRAME_HEADER + root.0] = t.0;
    }

    pub fn mark(&self) -> Mark {
        Mark(self.slots().len())
    }

    /// The roots after the mark.
    pub fn since(&self, mark: Mark) -> impl Iterator<Item = Term<'_>> {
        (0..self.count(mark)).map(move |i| self.get(mark.root(i)))
    }

    /// The number of roots after the mark. Panics if the frame is shorter.
    pub fn count(&self, mark: Mark) -> usize {
        let count = self.slots().len().checked_sub(mark.0);
        count.expect("a mark in the frame")
    }

    /// Removes the roots after the mark.
    #[inline]
    pub fn truncate(&self, mark: Mark) {
        let frame = self.frame();
        let len = FRAME_HEADER + mark.0;
        if len < frame.len() {
            // `SmallVec::truncate` drops the words one by one.
            unsafe { frame.set_len(len) };
        }
    }

    /// Replaces the roots after the mark with `t`.
    #[inline]
    pub fn keep(&self, mark: Mark, t: Term) -> Root {
        self.truncate(mark);
        self.root(t)
    }

    pub(crate) fn current(&self) -> usize {
        self.ctx().current
    }

    pub(crate) fn scheduler_count(&self) -> usize {
        self.ctx().global.scheds.len()
    }

    pub(crate) fn is_open(&self, pid: usize) -> bool {
        is_open(self.ctx().global, pid)
    }

    /// Keeps the blocks that now have an owner until the drop of the pin, also in a
    /// collection.
    pub(crate) fn pin(&self) -> Pin {
        Pin::new(self.ctx())
    }

    pub(crate) fn yield_if_full(&self) {
        yield_if_full(self.ctx());
    }

    /// The end of the process releases the tables that it has fixed.
    pub(crate) fn note_fixed_table(&self) {
        let process = cur_proc(self.ctx());
        process.fixes_tables.store(true, Ordering::Release);
    }

    pub fn badarg(&self) -> Ret<'static> {
        Ret(raise_badarg(self.ctx()), PhantomData)
    }

    /// Raises the error `{Tag, Culprit}`.
    pub fn raise_pair(&self, tag: &[u8], culprit: Term) -> Ret<'static> {
        let raised = raise_pair(self.ctx(), atom_intern(tag), culprit.0);
        Ret(raised, PhantomData)
    }

    /// Copies the young parts of `t` to the old space.
    pub(crate) fn share(&self, t: Term) -> Shared<'_> {
        Shared(promote_term(self.ctx(), t.0), PhantomData)
    }

    pub(crate) fn shared_tuple(&self, fields: &[Shared]) -> Shared<'_> {
        let fields: SmallVec<[Promoted; 8]> = fields.iter().map(|field| field.0).collect();
        Shared(shared_tuple(self.ctx(), &fields), PhantomData)
    }

    pub(crate) fn shared_list(&self, items: &[Shared]) -> Shared<'_> {
        let items: Vec<Promoted> = items.iter().map(|item| item.0).collect();
        Shared(shared_list(self.ctx(), &items), PhantomData)
    }

    /// Sends a message and wakes its receiver.
    pub(crate) fn send(&self, to: usize, msg: Shared) {
        push_and_wake(self.ctx(), to, msg.0);
    }

    /// The result of an operation of `mana_rt_arith`, or None after a raise.
    pub fn arith(&self, op: u64, a: Term, b: Term) -> Option<Term<'_>> {
        self.unless_raised(mana_rt_arith(self.ctx(), op, a.0, b.0))
    }

    /// A rounding of `mana_rt_f2i`, or None after a raise.
    pub fn round(&self, mode: u64, t: Term<'_>) -> Option<Term<'_>> {
        self.unless_raised(mana_rt_f2i(self.ctx(), mode, t.0))
    }

    /// `float/1`, or None after a raise.
    pub fn to_float(&self, t: Term<'_>) -> Option<Term<'_>> {
        self.unless_raised(mana_rt_to_float(self.ctx(), t.0))
    }

    fn unless_raised(&self, t: u64) -> Option<Term<'_>> {
        (t != EXC_SENTINEL).then_some(Term(t, PhantomData))
    }

    pub fn float(&self, value: f64) -> Term<'_> {
        Term(box_float(self.ctx(), value), PhantomData)
    }

    pub fn integer(&self, negative: bool, limbs: &[u64]) -> Term<'_> {
        Term(make_int_mag(self.ctx(), negative, limbs), PhantomData)
    }

    pub fn tuple(&mut self, fields: &[Field]) -> Root {
        let p = self.alloc(1 + fields.len());
        let slots = self.slots();
        unsafe {
            *p = tuple_header(fields.len());
            for (i, field) in fields.iter().enumerate() {
                *p.add(1 + i) = match field {
                    Field::Root(root) => slots[root.0],
                    Field::Immediate(t) => t.0,
                };
            }
        }
        self.root(Term(p as u64, PhantomData))
    }

    /// Replaces the roots after the mark with the tuple of them.
    pub fn tuple_from(&mut self, mark: Mark) -> Root {
        let n = self.count(mark);
        let p = self.alloc(1 + n);
        unsafe {
            *p = tuple_header(n);
            std::ptr::copy_nonoverlapping(self.slots()[mark.0..].as_ptr(), p.add(1), n);
        }
        self.keep(mark, Term(p as u64, PhantomData))
    }

    /// Replaces the roots after the mark, which are keys and values in turn, with
    /// the map of them. The last value of a key wins.
    pub fn map_from(&mut self, mark: Mark) -> Root {
        let n = self.count(mark) / 2;
        let p = self.alloc(1 + 2 * n);
        unsafe {
            *p = ((n as u64) << 8) | KIND_MAP;
            for (i, pair) in self.slots()[mark.0..].chunks_exact(2).enumerate() {
                *p.add(1 + i) = pair[0];
                *p.add(1 + n + i) = pair[1];
            }
        }
        // A map with many keys becomes a tree, which can collect.
        let map = self.linked(|ctx| mana_rt_map_norm(ctx, p as u64));
        self.keep(mark, Term(map, PhantomData))
    }

    /// Replaces the roots after the mark with the list of them.
    pub fn list_from(&mut self, mark: Mark) -> Root {
        self.root(Term::NIL);
        self.list_onto(mark)
    }

    /// `list_from`, but the last root is the tail of the list. There must be one.
    pub fn list_onto(&mut self, mark: Mark) -> Root {
        let mut items = self.count(mark).checked_sub(1).expect("a tail");
        while items > 0 {
            let n = items.min(CELLS_AT_ONCE);
            let cells = self.alloc(2 * n);
            items -= n;
            let slots = &mut self.frame.get_mut()[FRAME_HEADER + mark.0 + items..];
            let mut tail = slots[n];
            for (i, &item) in slots[..n].iter().enumerate().rev() {
                unsafe {
                    let cell = cells.add(2 * i);
                    *cell = item;
                    *cell.add(1) = tail;
                    tail = cell as u64 | TAG_CONS;
                }
            }
            slots[0] = tail;
            self.truncate(Mark(mark.0 + items + 1));
        }
        mark.root(0)
    }

    /// Replaces the list at `list` with `[Head | List]`.
    #[inline]
    pub fn prepend(&mut self, list: Root, head: impl Into<Field>) {
        let cell = self.alloc(2);
        unsafe {
            *cell = self.field(head.into());
            *cell.add(1) = self.get(list).0;
        }
        self.set(list, Term(cell as u64 | TAG_CONS, PhantomData));
    }

    pub fn binary(&mut self, bytes: &[u8]) -> Root {
        let words = 1 + bytes.len().div_ceil(8);
        let p = self.alloc(words);
        unsafe {
            // The bytes after the last one are zero.
            *p.add(words - 1) = 0;
            *p = ((bytes.len() as u64) << 8) | KIND_BIN;
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p.add(1).cast(), bytes.len());
        }
        self.root(Term(p as u64, PhantomData))
    }

    /// The list of the bytes.
    pub fn byte_list(&mut self, bytes: &[u8]) -> Root {
        self.call(|ctx| bytes_to_byte_list(ctx, bytes))
    }

    /// The bytes of `bin` in the range. Panics if `bin` does not have them.
    pub fn slice(&mut self, bin: Root, range: Range<usize>) -> Root {
        let (start, len) = (range.start as u64, range.len() as i64);
        let word = self.get(bin).0;
        let part = self.call(|ctx| mana_rt_bin_slice(ctx, word, start, len));
        assert!(self.get(part).0 != EXC_SENTINEL, "a range of the binary");
        part
    }

    /// `binary_part/3`, or None after a raise.
    pub fn binary_part(&mut self, bin: Root, start: Root, len: Root) -> Option<Root> {
        let mark = self.mark();
        let [bin, start, len] = [bin, start, len].map(|root| self.get(root).0);
        let part = self.call(|ctx| mana_rt_binary_part(ctx, bin, start, len));
        if self.get(part).0 == EXC_SENTINEL {
            self.truncate(mark);
            return None;
        }
        Some(part)
    }

    /// `fun Module:Name/Arity`. The arity must be at most `MAX_ARITY`.
    pub fn external_fun(
        &mut self,
        module: Term<'static>,
        name: Term<'static>,
        arity: usize,
    ) -> Root {
        assert!(module.as_atom().is_some() && name.as_atom().is_some() && arity <= MAX_ARITY);
        self.call(|ctx| mana_rt_make_fun(ctx, module.0, name.0, Term::size(arity).0))
    }

    fn field(&self, field: Field) -> u64 {
        match field {
            Field::Root(root) => self.get(root).0,
            Field::Immediate(t) => t.0,
        }
    }

    /// The caller fills the words before the next allocation.
    #[inline]
    fn alloc(&mut self, words: usize) -> *mut u64 {
        let ctx = self.ctx();
        if words <= free_words(ctx) {
            let p = ctx.heap_top;
            ctx.heap_top = unsafe { p.add(words) };
            return p;
        }
        self.linked(|ctx| mana_rt_alloc_slow(ctx, words as u64))
    }

    /// Roots the result of a function that can collect. That function roots its own
    /// arguments.
    fn call(&mut self, call: impl FnOnce(&mut ProcCtx) -> u64) -> Root {
        let t = self.linked(call);
        self.root(Term(t, PhantomData))
    }

    /// Calls a function that can collect, with the frame in the chain.
    fn linked<T>(&mut self, call: impl FnOnce(&mut ProcCtx) -> T) -> T {
        let ctx = self.ctx.as_ptr();
        let frame = self.frame.get_mut();
        let outer = unsafe { (*ctx).roots_head };
        frame[0] = outer;
        frame[1] = (frame.len() - FRAME_HEADER) as u64;
        let _link = Link {
            ctx: self.ctx,
            outer,
        };
        // The collector writes to the slots, so the pointer must be mutable, and no
        // reference to the slots may be alive during the call.
        unsafe {
            (*ctx).roots_head = frame.as_mut_ptr() as u64;
            call(&mut *ctx)
        }
    }
}

fn tuple_header(arity: usize) -> u64 {
    ((arity as u64) << 8) | KIND_TUPLE
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The files that must not reach a term without the heap, and the names that
    /// they can import from this crate. None of these names gives a raw word of a
    /// term that can move.
    const CONVERTED: [(&str, &str, &[&str]); 4] = [
        (
            "ets.rs",
            include_str!("ets.rs"),
            &[
                "blocks::{Block,Pin,TermMap}",
                "heap::{Arg,Ctx,Heap,Hold,Ret,Root,Shared,Term}",
                "match_spec::{compiled_spec,ground_key,keeps_key,may_match,parse_match_spec,\
                 run_match_spec,Clause,COMPILED}",
                "rows::{Key,Place,Rows}",
                "system::monotonic_epoch",
                "AR_ADD",
            ],
        ),
        (
            "match_spec.rs",
            include_str!("match_spec.rs"),
            &[
                "heap::{Arg,Ctx,Heap,Mark,Ret,Root,Term}",
                "{AR_ABS,AR_ADD,AR_BAND,AR_BNOT,AR_BOR,AR_BSL,AR_BSR,AR_BXOR,AR_FDIV,AR_IDIV,\
                 AR_MUL,AR_NEG,AR_REM,AR_SUB,F2I_CEIL,F2I_FLOOR,F2I_ROUND,F2I_TRUNC}",
            ],
        ),
        (
            "etf.rs",
            include_str!("etf.rs"),
            &[
                "apply::exports",
                "atomics::ARRAY_REF",
                "bigint::mag_from_bytes_le",
                "heap::{Arg,Ctx,Heap,Map,Mark,Ret,Root,Term,View}",
                "term::{atom_exists,ATOM_MAX_CHARS}",
                "{MAX_ARITY,REF_TAG4}",
            ],
        ),
        (
            "decode_packet.rs",
            include_str!("decode_packet.rs"),
            &["heap::{Arg,Ctx,Heap,Ret,Root,Term}"],
        ),
    ];

    /// What a source has that would give it another access to terms.
    fn violations(source: &str, allowed: &[&str]) -> Vec<String> {
        let lines = source.lines().map(str::trim);
        let code: Vec<&str> = lines.filter(|line| !line.starts_with("//")).collect();
        let mut code = code.join(" ").replace("pub(crate)", "pub");
        let mut found = Vec::new();
        while let Some(start) = code.find("use super::") {
            let end = start + code[start..].find(';').expect("the end of the import");
            let import = code[start + "use super::".len()..end].replace(' ', "");
            let import = import.replace(",}", "}");
            if !allowed.contains(&import.as_str()) {
                found.push(format!("use super::{import}"));
            }
            code.replace_range(start..=end, "");
        }
        let words = code.split(|c: char| !c.is_alphanumeric() && c != '_');
        let forbidden = ["unsafe", "crate", "super", "macro_rules", "include", "mod"];
        found.extend(words.filter(|w| forbidden.contains(w)).map(String::from));
        let dense = code.replace(' ', "");
        let calls = [
            ".raw(",
            "::raw",
            ".term(",
            "::term",
            "Block::copy",
            ".leak(",
            "::leak",
        ];
        found.extend(
            calls
                .iter()
                .filter(|c| dense.contains(**c))
                .map(|c| c.to_string()),
        );
        found
    }

    #[test]
    #[cfg_attr(miri, ignore = "slow, and no unsafe code")]
    fn converted_files_reach_terms_only_through_the_heap() {
        for (file, source, allowed) in CONVERTED {
            assert_eq!(violations(source, allowed), [""; 0], "{file}");
        }
    }

    #[test]
    #[cfg_attr(miri, ignore = "slow, and no unsafe code")]
    fn the_scan_finds_other_ways_to_a_term() {
        let allowed = ["heap::{Heap,Root}"];
        assert_eq!(
            violations("use super::heap::{\n    Heap,\n    Root,\n};", &allowed),
            [""; 0]
        );
        for source in [
            "use super::*;",
            "use super::heap::{Heap, Root, Term};",
            "use crate::term::Roots;",
            "mod more;",
            "fn f(t: u64) -> Block { Block::copy(t) }",
            "fn f() { super::alloc_nursery(ctx, 1); }",
            "fn f(b: &Block) -> u64 { b.term() }",
            "fn f(b: &Block) -> u64 { Block::term(b) }",
            "fn f(b: &Block) -> u64 {\n    b\n        .term()\n}",
            "fn f(t: Term) -> u64 { unsafe { t.raw() } }",
        ] {
            assert!(!violations(source, &allowed).is_empty(), "{source}");
        }
    }

    fn context() -> &'static mut ProcCtx {
        unsafe { &mut *mana_rt_init() }
    }

    /// Moves the young terms, and the old space too if `major`.
    fn collect(heap: &mut Heap, major: bool) {
        let limit = if major { 0 } else { usize::MAX };
        heap.linked(|ctx| {
            ctx.global.old_limit.store(limit, Ordering::Relaxed);
            let words = free_words(ctx) + 1;
            mana_rt_alloc_slow(ctx, words as u64);
        });
    }

    fn numbers(heap: &Heap, list: Root) -> Vec<u8> {
        let items = heap.get(list).as_list().expect("a list");
        items
            .iter()
            .map(|t| t.as_bytes().expect("a binary")[0])
            .collect()
    }

    #[test]
    fn roots_follow_their_terms() {
        let (mut heap, []) = Heap::enter(context().into(), []);
        let first = heap.binary(b"first");
        for major in [false, true, false, true] {
            let young = heap.binary(b"young");
            collect(&mut heap, major);
            assert_eq!(heap.get(first).as_bytes(), Some(&b"first"[..]));
            assert_eq!(heap.get(young).as_bytes(), Some(&b"young"[..]));
        }
    }

    /// A map of many keys is a tree, which needs a second allocation.
    #[test]
    fn a_map_of_any_size_keeps_its_pairs() {
        let (mut heap, []) = Heap::enter(context().into(), []);
        for n in [0, 1, 32, 33, 100] {
            let mark = heap.mark();
            for i in 0..n {
                heap.binary(&[i]);
                heap.binary(&[i, i]);
            }
            let map = heap.map_from(mark);
            collect(&mut heap, false);
            collect(&mut heap, true);
            let map = heap.get(map).as_map().expect("a map");
            assert_eq!(map.size(), n as usize);
            assert_eq!(map.as_flat().is_some(), n <= 32);
            let mut keys = Vec::new();
            for (key, value) in map.pairs() {
                let &[i] = key.as_bytes().expect("a binary") else {
                    panic!("a key of one byte");
                };
                assert_eq!(value.as_bytes(), Some(&[i, i][..]));
                assert!(map.get(key).is_some_and(|found| found.is(value)));
                keys.push(i);
            }
            keys.sort_unstable();
            assert!(keys.into_iter().eq(0..n));
        }
    }

    #[test]
    fn a_nested_frame_keeps_the_outer_one() {
        let (mut heap, []) = Heap::enter(context().into(), []);
        let outer = heap.binary(b"outer");
        heap.linked(|ctx| {
            let mut roots = Roots::new(ctx);
            let word = bytes_to_new_bin(roots.ctx, b"frame");
            let place = roots.push(word);
            let (mut heap, []) = Heap::enter(Ctx::from(&mut *roots.ctx), []);
            let inner = heap.binary(b"inner");
            collect(&mut heap, false);
            collect(&mut heap, true);
            assert_eq!(heap.get(inner).as_bytes(), Some(&b"inner"[..]));
            drop(heap);
            let t = unsafe { Term::from_raw(roots.get(place)) };
            assert_eq!(t.as_bytes(), Some(&b"frame"[..]));
        });
        assert_eq!(heap.get(outer).as_bytes(), Some(&b"outer"[..]));
    }

    #[test]
    fn a_list_of_any_length_keeps_its_order() {
        let (mut heap, []) = Heap::enter(context().into(), []);
        for n in [0, 1, CELLS_AT_ONCE, CELLS_AT_ONCE + 1, 3 * CELLS_AT_ONCE] {
            let mark = heap.mark();
            for i in 0..n {
                heap.binary(&[i as u8]);
            }
            let list = heap.list_from(mark);
            assert_eq!(heap.count(mark), 1);
            collect(&mut heap, false);
            let expected: Vec<u8> = (0..n).map(|i| i as u8).collect();
            assert_eq!(numbers(&heap, list), expected);
        }
    }

    #[test]
    fn a_new_object_replaces_its_roots() {
        let (mut heap, []) = Heap::enter(context().into(), []);
        let mark = heap.mark();
        for i in 0..3 {
            heap.binary(&[i]);
        }
        let tuple = heap.tuple_from(mark);
        let tail = heap.keep(mark.after(1), Term::NIL);
        heap.prepend(tail, tuple);
        collect(&mut heap, true);
        let (head, rest) = heap.get(tail).as_cons().expect("a cons cell");
        assert!(rest.is_nil());
        let fields = head.as_tuple().expect("a tuple");
        let bytes: Vec<u8> = fields.iter().map(|t| t.as_bytes().unwrap()[0]).collect();
        assert_eq!(bytes, [0, 1, 2]);
    }

    #[test]
    fn a_panic_unlinks_the_frame() {
        let (mut heap, []) = Heap::enter(context().into(), []);
        let call = std::panic::AssertUnwindSafe(|| heap.linked(|_| panic!("expected")));
        assert!(std::panic::catch_unwind(call).is_err());
        assert_eq!(heap.ctx().roots_head, 0);
    }
}
