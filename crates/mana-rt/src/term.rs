use super::*;

pub use mana_abi::*;

pub(crate) const NURSERY_WORDS: usize = 16 * 1024;

/// A nursery grows past this size only for an object that does not fit. Each
/// scheduler has one.
pub(crate) const MAX_NURSERY_WORDS: usize = 4 * 1024 * 1024;

pub(crate) fn nursery_words_override() -> Option<usize> {
    std::env::var("MANA_NURSERY_WORDS").ok()?.parse().ok()
}

pub(crate) fn initial_nursery_words() -> usize {
    nursery_words_override().unwrap_or(NURSERY_WORDS)
}

pub(crate) const OLD_CHUNK_WORDS: usize = 64 * 1024;

pub(crate) const OLD_LIMIT_INIT: usize = 4 * OLD_CHUNK_WORDS;

/// This is a reservation only. Anonymous pages commit lazily on the first
/// touch.
pub(crate) const STACK_BYTES: usize = 256 * 1024 * 1024; // TODO(stacks): make the stack growable

/// This is a reservation only. Anonymous pages commit lazily on the first
/// touch.
pub(crate) const ROOT_STACK_BYTES: usize = 512 * 1024 * 1024;

pub(crate) const REDUCTIONS_PER_SLICE: i64 = 4000;

pub(crate) struct Chunk {
    pub(crate) start: *mut u64,
    pub(crate) top: *mut u64,
    pub(crate) end: *mut u64,
    pub(crate) words: usize,
}

unsafe impl Send for Chunk {}

/// The system gets a space of this size back at once. The allocator would keep it.
const MAPPED_WORDS: usize = 128 * 1024;

pub(crate) fn alloc_space(words: usize) -> *mut u64 {
    if words >= MAPPED_WORDS {
        let access = libc::PROT_READ | libc::PROT_WRITE;
        let flags = libc::MAP_PRIVATE | libc::MAP_ANON;
        let p = unsafe { libc::mmap(std::ptr::null_mut(), words * 8, access, flags, -1, 0) };
        if p == libc::MAP_FAILED {
            out_of_memory();
        }
        return p as *mut u64;
    }
    let layout = std::alloc::Layout::from_size_align(words * 8, 8).expect("bad heap size");
    let p = unsafe { std::alloc::alloc(layout) } as *mut u64;
    if p.is_null() {
        out_of_memory();
    }
    p
}

fn out_of_memory() -> ! {
    eprintln!("mana: out of memory");
    std::process::exit(70);
}

pub(crate) unsafe fn free_space(p: *mut u64, words: usize) {
    if words >= MAPPED_WORDS {
        let status = unsafe { libc::munmap(p as *mut libc::c_void, words * 8) };
        assert_eq!(status, 0, "munmap of a space");
        return;
    }
    let layout = std::alloc::Layout::from_size_align(words * 8, 8).unwrap();
    unsafe { std::alloc::dealloc(p as *mut u8, layout) };
}

pub(crate) fn payload_words(header: u64) -> usize {
    match header & 0xff {
        KIND_TUPLE => (header >> 8) as usize,
        KIND_FLOAT => 1,
        KIND_FUN => 1 + fun_captures(header),
        KIND_MAP => 2 * (header >> 8) as usize,
        KIND_MAP_TREE => 1 + node_words(header),
        KIND_MAP_NODE => node_words(header),
        KIND_BIN => (((header & !BIN_BUFFER) >> 8) as usize).div_ceil(8),
        KIND_SUBBIN => 2,
        KIND_BIGNUM => (header >> 9) as usize,
        _ => 0,
    }
}

pub(crate) fn make_pid(id: usize) -> u64 {
    ((id as u64) << 4) | PID_TAG4
}

pub(crate) fn pid_id(t: u64) -> Option<usize> {
    (t & 0xF == PID_TAG4).then_some((t >> 4) as usize)
}

#[derive(Default)]
pub(crate) struct KnownAtoms {
    pub(crate) normal: u64,
    pub(crate) killed: u64,
    pub(crate) kill: u64,
    pub(crate) exit_up: u64,
    pub(crate) down_up: u64,
    pub(crate) process: u64,
    pub(crate) noproc: u64,
    pub(crate) true_a: u64,
    pub(crate) false_a: u64,
    pub(crate) badarg: u64,
    pub(crate) error_a: u64,
    pub(crate) badmap: u64,
    pub(crate) badkey: u64,
    pub(crate) undef: u64,
    pub(crate) ok: u64,
    pub(crate) module: u64,
    pub(crate) nofile: u64,
    pub(crate) value: u64,
    pub(crate) undefined: u64,
    pub(crate) badarith: u64,
    pub(crate) erlang: u64,
    pub(crate) apply: u64,
    pub(crate) on_heap: u64,
    pub(crate) infinity: u64,
}

pub(crate) static KNOWN: std::sync::OnceLock<KnownAtoms> = std::sync::OnceLock::new();

pub(crate) fn known() -> &'static KnownAtoms {
    KNOWN.get().expect("atom table not registered")
}

#[no_mangle]
pub extern "C" fn mana_rt_register_atoms(
    normal: u64,
    killed: u64,
    kill: u64,
    exit_up: u64,
    down_up: u64,
    process: u64,
    noproc: u64,
    true_a: u64,
    false_a: u64,
    badarg: u64,
    error_a: u64,
    badmap: u64,
    badkey: u64,
    undef: u64,
    ok: u64,
    module: u64,
    nofile: u64,
    value: u64,
    undefined: u64,
    badarith: u64,
) {
    let _ = KNOWN.set(KnownAtoms {
        normal,
        killed,
        kill,
        exit_up,
        down_up,
        process,
        noproc,
        true_a,
        false_a,
        badarg,
        error_a,
        badmap,
        badkey,
        undef,
        ok,
        module,
        nofile,
        value,
        undefined,
        badarith,
        erlang: atom_intern(b"erlang"),
        apply: atom_intern(b"apply"),
        on_heap: atom_intern(b"on_heap"),
        infinity: atom_intern(b"infinity"),
    });
}

pub(crate) fn make_ref_term() -> u64 {
    ((REF_COUNTER.fetch_add(1, Ordering::Relaxed) as u64) << 4) | REF_TAG4
}

pub(crate) fn in_my_nursery(ctx: &ProcCtx, addr: u64) -> bool {
    let start = ctx.nursery_start as u64;
    addr >= start && addr < start + (ctx.nursery_words as u64) * 8
}

pub(crate) const ATOM_MAX_CHARS: usize = 255;

pub(crate) fn atom_exists(name: &[u8]) -> bool {
    atom_table_lock().read().unwrap().contains_key(name)
}

pub(crate) fn atom_bytes(t: u64) -> &'static [u8] {
    unsafe {
        let p = (t & !TAG_MASK) as *const u64;
        let len = *p as usize;
        std::slice::from_raw_parts(p.add(1) as *const u8, len)
    }
}

pub(crate) fn type_rank(t: u64) -> u8 {
    match t & TAG_MASK {
        TAG_SMALL => 0,
        TAG_ATOM => 1,
        _ if t == NIL => 7,
        TAG_CONS => 8,
        TAG_PID => {
            if t & 0xF == PID_TAG4 {
                4
            } else {
                2
            }
        }
        TAG_BOXED => {
            let header = unsafe { *(t as *const u64) };
            match header & 0xff {
                KIND_FLOAT => 0,
                KIND_FUN => 3,
                KIND_MAP | KIND_MAP_TREE => 6,
                KIND_BIN | KIND_SUBBIN => 9,
                KIND_BIGNUM => 0,
                _ => 5,
            }
        }
        _ => 10,
    }
}

pub(crate) fn num_val(t: u64) -> f64 {
    if t & TAG_MASK == TAG_SMALL {
        return ((t as i64) >> 3) as f64;
    }
    if let Some((neg, mag)) = bignum_parts(t) {
        let v = bigint::mag_to_f64(mag);
        return if neg { -v } else { v };
    }
    f64::from_bits(unsafe { *(t as *const u64).add(1) })
}

#[no_mangle]
pub extern "C" fn mana_rt_note_raise(msg: *const u8, len: u64, reason: u64) {
    if std::env::var_os("MANA_DEBUG_RAISE").is_some() {
        let m = unsafe { std::slice::from_raw_parts(msg, len as usize) };
        eprintln!(
            "mana: raise in {}: {}",
            String::from_utf8_lossy(m),
            term_text(reason)
        );
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_note_badarg(msg: *const u8, len: u64) {
    if std::env::var_os("MANA_DEBUG_BADARG").is_some() {
        let m = unsafe { std::slice::from_raw_parts(msg, len as usize) };
        eprintln!("mana: badarg raised in {}", String::from_utf8_lossy(m));
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_unsupported(msg: *const u8, len: u64) -> ! {
    report_unsupported(unsafe { std::slice::from_raw_parts(msg, len as usize) });
    std::process::exit(1)
}

/// `mana_rt_unsupported` for a function whose callers check for an exception.
#[no_mangle]
pub extern "C" fn mana_rt_raise_unsupported(ctx: *mut ProcCtx, msg: *const u8, len: u64) -> u64 {
    let msg = unsafe { std::slice::from_raw_parts(msg, len as usize) };
    raise_unsupported(unsafe { &mut *ctx }, msg)
}

pub(crate) fn raise_unsupported(ctx: &mut ProcCtx, msg: &[u8]) -> u64 {
    report_unsupported(msg);
    let tag = Promoted::immediate(atom_intern(b"unsupported"));
    let msg = shared_bin(ctx, msg);
    ctx.exc_class = atom_error();
    ctx.exc_reason = shared_tuple(ctx, &[tag, msg]).term();
    EXC_SENTINEL
}

/// A call of a function that is not in the program.
#[no_mangle]
pub extern "C" fn mana_rt_raise_missing(ctx: *mut ProcCtx, msg: *const u8, len: u64) -> u64 {
    report_unsupported(unsafe { std::slice::from_raw_parts(msg, len as usize) });
    raise_atom(unsafe { &mut *ctx }, b"undef")
}

fn report_unsupported(msg: &[u8]) {
    eprintln!(
        "mana: reached an unsupported construct: {}",
        String::from_utf8_lossy(msg)
    );
}

/// The number of bits of a segment that a program builds, as a small integer.
/// `source` is the binary to copy, or 0 for an integer. The check of its length
/// is here, because the allocation of a huge size would end the program. A part of
/// a binary must be a whole number of bytes.
#[no_mangle]
pub extern "C" fn mana_rt_segment_bits(
    ctx: *mut ProcCtx,
    size: u64,
    unit: u64,
    source: u64,
) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let bits = match small_int(size) {
        Some(size) if size < 0 => return raise_badarg(ctx),
        Some(size) if unit > 1 && size >= 1 << 52 => None,
        Some(size) => (size as u64).checked_mul(unit),
        None if matches!(bignum_parts(size), Some((false, _))) => None,
        None => return raise_badarg(ctx),
    };
    let Some(bits) = bits.filter(|&bits| bits < 1 << 58) else {
        return raise_atom(ctx, b"system_limit");
    };
    if source != 0 && bin_parts(source).is_none_or(|(_, len)| bits.div_ceil(8) > len as u64) {
        return raise_badarg(ctx);
    }
    if source != 0 && bits % 8 != 0 {
        // TODO(bitstring)
        return raise_unsupported(ctx, format!("a binary segment of {bits} bits").as_bytes());
    }
    bits << 3 | TAG_SMALL
}

pub(crate) fn raise_badarg(ctx: &mut ProcCtx) -> u64 {
    if std::env::var_os("MANA_DEBUG_BADARG").is_some() {
        eprintln!(
            "mana: badarg raised at:\n{}",
            std::backtrace::Backtrace::force_capture()
        );
    }
    ctx.error_site = None;
    ctx.exc_class = atom_error();
    ctx.exc_reason = known().badarg;
    EXC_SENTINEL
}

/// Raises an error whose reason is the atom `reason`.
pub(crate) fn raise_atom(ctx: &mut ProcCtx, reason: &[u8]) -> u64 {
    if reason == b"badarg" {
        return raise_badarg(ctx);
    }
    // An atom does not tell this error from an earlier one with a known function.
    ctx.error_site = None;
    ctx.exc_class = atom_error();
    ctx.exc_reason = atom_intern(reason);
    EXC_SENTINEL
}

pub(crate) fn atom_error() -> u64 {
    known().error_a
}

/// The words that the nursery has left before the slow path of the allocator.
pub(crate) fn free_words(ctx: &ProcCtx) -> usize {
    (ctx.heap_end as usize).saturating_sub(ctx.heap_top as usize) / 8
}

pub(crate) fn alloc_nursery(ctx: &mut ProcCtx, words: usize) -> *mut u64 {
    if words > free_words(ctx) {
        return mana_rt_alloc_slow(ctx, words as u64);
    }
    let p = ctx.heap_top;
    ctx.heap_top = unsafe { p.add(words) };
    p
}

pub(crate) fn tuple_term(ctx: &mut ProcCtx, elems: &[u64]) -> u64 {
    let mut roots = Roots::new(ctx);
    for &e in elems {
        roots.push(e);
    }
    let t = alloc_nursery(roots.ctx, 1 + elems.len());
    unsafe {
        *t = ((elems.len() as u64) << 8) | KIND_TUPLE;
        for i in 0..elems.len() {
            *t.add(1 + i) = roots.get(i);
        }
    }
    t as u64
}

pub(crate) fn small_int(t: u64) -> Option<i64> {
    (t & TAG_MASK == TAG_SMALL).then_some(t as i64 >> 3)
}

pub(crate) fn tuple_elems(t: u64) -> Option<&'static [u64]> {
    if t & TAG_MASK != TAG_BOXED || t == 0 {
        return None;
    }
    let p = t as *const u64;
    let header = unsafe { *p };
    (header & 0xff == KIND_TUPLE)
        .then(|| unsafe { std::slice::from_raw_parts(p.add(1), (header >> 8) as usize) })
}

/// The elements of a proper list.
pub(crate) fn list_elems(list: u64) -> Option<Vec<u64>> {
    let mut out = Vec::new();
    let mut cur = list;
    while cur != NIL {
        if cur & TAG_MASK != TAG_CONS {
            return None;
        }
        let p = (cur & !TAG_MASK) as *const u64;
        out.push(unsafe { *p });
        cur = unsafe { *p.add(1) };
    }
    Some(out)
}

pub(crate) fn bool_term(v: bool) -> u64 {
    if v {
        known().true_a
    } else {
        known().false_a
    }
}

pub(crate) fn as_bool(t: u64) -> Option<bool> {
    match t {
        t if t == known().true_a => Some(true),
        t if t == known().false_a => Some(false),
        _ => None,
    }
}

pub(crate) fn small_of(v: i64) -> u64 {
    ((v << 3) as u64) | TAG_SMALL
}

/// A growable GC root frame. A term that is pushed stays valid across
/// allocations when it is read back with `get`.
// TODO(rooted-type): move the files that use this to `Heap`.
pub(crate) struct Roots<'a> {
    pub(crate) ctx: &'a mut ProcCtx,
    words: Vec<u64>,
}

impl<'a> Roots<'a> {
    pub(crate) fn new(ctx: &'a mut ProcCtx) -> Self {
        let mut words = Vec::with_capacity(8);
        words.extend([ctx.roots_head, 0]);
        let mut r = Roots { ctx, words };
        r.install();
        r
    }

    fn install(&mut self) {
        self.words[1] = self.words.len() as u64 - 2;
        self.ctx.roots_head = self.words.as_mut_ptr() as u64;
    }

    pub(crate) fn len(&self) -> usize {
        self.words.len() - 2
    }

    pub(crate) fn extend(&mut self, terms: impl Iterator<Item = u64>) {
        self.words.extend(terms);
        self.install();
    }

    pub(crate) fn push(&mut self, t: u64) -> usize {
        self.words.push(t);
        self.install();
        self.len() - 1
    }

    pub(crate) fn get(&self, i: usize) -> u64 {
        self.words[2 + i]
    }

    pub(crate) fn set(&mut self, i: usize, t: u64) {
        self.words[2 + i] = t;
    }

    pub(crate) fn truncate(&mut self, n: usize) {
        self.words.truncate(2 + n);
        self.install();
    }

    /// A cons cell from two rooted terms. The result is not rooted.
    pub(crate) fn cons(&mut self, head: usize, tail: usize) -> u64 {
        let cell = alloc_nursery(self.ctx, 2);
        unsafe {
            *cell = self.get(head);
            *cell.add(1) = self.get(tail);
        }
        cell as u64 | TAG_CONS
    }

    /// Replaces the rooted list `list` with `[head | list]`.
    pub(crate) fn prepend(&mut self, list: usize, head: u64) {
        let h = self.push(head);
        let cell = self.cons(h, list);
        self.truncate(h);
        self.set(list, cell);
    }
}

impl Drop for Roots<'_> {
    fn drop(&mut self) {
        self.ctx.roots_head = self.words[0];
    }
}

pub(crate) fn atom_by_name(name: &str) -> u64 {
    let k = known();
    match name {
        "badmap" => k.badmap,
        "badkey" => k.badkey,
        "value" => k.value,
        other => panic!("atom_by_name: '{}' is not registered", other),
    }
}

// Closed-world atom table. Codegen plants one pointer per atom static in
// the `mana_atoms` section. The linker deduplicates them (linkonce_odr) and
// provides the bounds: __start/__stop on ELF, section$start/section$end on
// Mach-O. Every program registers the
// well-known atoms, so the section is never empty.
extern "C" {
    #[cfg_attr(
        target_os = "macos",
        link_name = "\u{1}section$start$__DATA$mana_atoms"
    )]
    static __start_mana_atoms: u64;
    #[cfg_attr(target_os = "macos", link_name = "\u{1}section$end$__DATA$mana_atoms")]
    static __stop_mana_atoms: u64;
}

// A unit test has no compiled program, so the linker of ELF has no section to
// take the bounds from. They are equal here: the table starts empty.
#[cfg(all(test, not(target_os = "macos")))]
std::arch::global_asm!(
    ".pushsection .data",
    ".balign 8",
    ".globl __start_mana_atoms",
    ".globl __stop_mana_atoms",
    "__start_mana_atoms:",
    "__stop_mana_atoms:",
    ".quad 0",
    ".popsection",
);

pub(crate) type AtomTable = std::sync::RwLock<rustc_hash::FxHashMap<&'static [u8], u64>>;

pub(crate) fn atom_table_lock() -> &'static AtomTable {
    static TABLE: std::sync::OnceLock<AtomTable> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        let mut map = rustc_hash::FxHashMap::default();
        unsafe {
            let start = &raw const __start_mana_atoms;
            let stop = &raw const __stop_mana_atoms;
            let n = (stop as usize - start as usize) / 8;
            for i in 0..n {
                let p = *start.add(i);
                if p != 0 {
                    let atom = p | TAG_ATOM;
                    map.insert(atom_bytes(atom), atom);
                }
            }
        }
        std::sync::RwLock::new(map)
    })
}

pub(crate) fn atom_lookup(bytes: &[u8]) -> Option<u64> {
    atom_table_lock().read().unwrap().get(bytes).copied()
}

pub(crate) fn atom_intern(bytes: &[u8]) -> u64 {
    if let Some(a) = atom_lookup(bytes) {
        return a;
    }
    let mut map = atom_table_lock().write().unwrap();
    if let Some(&a) = map.get(bytes) {
        return a;
    }
    let words = 1 + bytes.len().div_ceil(8);
    let p = alloc_space(words);
    unsafe {
        *p = bytes.len() as u64;
        if !bytes.len().is_multiple_of(8) {
            *p.add(words - 1) = 0;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p.add(1) as *mut u8, bytes.len());
    }
    let atom = (p as u64) | TAG_ATOM;
    let key: &'static [u8] = Box::leak(bytes.to_vec().into_boxed_slice());
    map.insert(key, atom);
    atom
}

pub(crate) fn find_atom(name: &str) -> Option<u64> {
    atom_lookup(name.as_bytes())
}

/// BEAM treats the exit reasons normal, shutdown, and {shutdown, _} as
/// orderly termination. It logs nothing for them.
pub(crate) fn exit_reason_is_quiet(r: u64) -> bool {
    if r == known().normal {
        return true;
    }
    if r & TAG_MASK == TAG_ATOM {
        return atom_bytes(r) == b"shutdown";
    }
    if r & TAG_MASK == TAG_BOXED && r != 0 {
        let header = unsafe { *(r as *const u64) };
        if header & 0xff == KIND_TUPLE && (header >> 8) == 2 {
            let first = unsafe { *(r as *const u64).add(1) };
            return first & TAG_MASK == TAG_ATOM && atom_bytes(first) == b"shutdown";
        }
    }
    false
}

pub(crate) fn interned_atom_count() -> u64 {
    atom_table_lock()
        .read()
        .map(|m| m.len() as u64)
        .unwrap_or(0)
}
