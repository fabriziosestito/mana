use super::*;

extern "C" {
    #[cfg_attr(
        target_os = "macos",
        link_name = "\u{1}section$start$__DATA$mana_attributes"
    )]
    static __start_mana_attributes: u64;
    #[cfg_attr(
        target_os = "macos",
        link_name = "\u{1}section$end$__DATA$mana_attributes"
    )]
    static __stop_mana_attributes: u64;
}

/// The attributes of a compiled module, as `module_info(attributes)` returns them.
/// The attribute `vsn` that the compiler of Erlang adds is not among them.
fn attributes_of(m: u64) -> u64 {
    let start = &raw const __start_mana_attributes;
    let stop = &raw const __stop_mana_attributes;
    let words = (stop as usize - start as usize) / 8;
    let entries = unsafe { std::slice::from_raw_parts(start, words) };
    let entry = entries
        .chunks_exact(2)
        .find(|entry| entry[0] | TAG_ATOM == m);
    entry.map_or(NIL, |entry| entry[1])
}

extern "C" {
    #[cfg_attr(
        target_os = "macos",
        link_name = "\u{1}section$start$__DATA$mana_exports"
    )]
    static __start_mana_exports: u64;
    #[cfg_attr(
        target_os = "macos",
        link_name = "\u{1}section$end$__DATA$mana_exports"
    )]
    static __stop_mana_exports: u64;
}

/// The `ccc` wrapper of an export. It takes `ctx` and then the arguments.
#[derive(Clone, Copy)]
pub(crate) struct CCode(usize);

/// The `tailcc` body of a fun. Only `mana_call_fun` can call it.
#[repr(transparent)]
#[derive(Clone, Copy)]
pub(crate) struct FunCode(usize);

impl FunCode {
    /// # Safety
    /// `fun` must be a fun term.
    pub(crate) unsafe fn of_fun(fun: u64) -> FunCode {
        FunCode(unsafe { *(fun as *const u64).add(1) } as usize)
    }
}

pub(crate) struct Export {
    c_code: CCode,
    fun_code: FunCode,
}

pub(crate) fn exports() -> &'static rustc_hash::FxHashMap<(u64, u64, u64), Export> {
    static TABLE: std::sync::OnceLock<rustc_hash::FxHashMap<(u64, u64, u64), Export>> =
        std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        let mut map = rustc_hash::FxHashMap::default();
        unsafe {
            let start = &raw const __start_mana_exports;
            let stop = &raw const __stop_mana_exports;
            let n = (stop as usize - start as usize) / 40;
            for i in 0..n {
                let e = start.add(5 * i);
                let (m, f, a, c_code, fun_code) = (*e, *e.add(1), *e.add(2), *e.add(3), *e.add(4));
                if m != 0 && f != 0 {
                    map.insert(
                        (m | TAG_ATOM, f | TAG_ATOM, a),
                        Export {
                            c_code: CCode(c_code as usize),
                            fun_code: FunCode(fun_code as usize),
                        },
                    );
                }
            }
        }
        map
    })
}

pub(crate) fn export_table() -> &'static rustc_hash::FxHashMap<(u64, u64, u64), CCode> {
    static TABLE: std::sync::OnceLock<rustc_hash::FxHashMap<(u64, u64, u64), CCode>> =
        std::sync::OnceLock::new();
    TABLE.get_or_init(|| exports().iter().map(|(k, v)| (*k, v.c_code)).collect())
}

// Compiled code reads only the leading ProcCtx fields, never `Global`.
#[allow(improper_ctypes)]
extern "C" {
    fn mana_call_fun(
        ctx: *mut ProcCtx,
        x0: u64,
        x1: u64,
        x2: u64,
        x3: u64,
        x4: u64,
        code: FunCode,
    ) -> u64;
}

pub(crate) unsafe fn call_fun_code(
    ctx: *mut ProcCtx,
    code: FunCode,
    argv: &[u64],
    fun_term: u64,
) -> u64 {
    let n = argv.len() + 1;
    let mut x = [0u64; NREG];
    if n <= NREG {
        x[..argv.len()].copy_from_slice(argv);
        x[argv.len()] = fun_term;
    } else {
        x[..NREG - 1].copy_from_slice(&argv[..NREG - 1]);
        let spill = unsafe { (*ctx).argv_spill };
        let rest: Vec<u64> = argv[NREG - 1..]
            .iter()
            .copied()
            .chain(std::iter::once(fun_term))
            .collect();
        assert!(
            rest.len() <= ARGV_SPILL_WORDS,
            "fun arity exceeds the argument spill"
        );
        for (i, v) in rest.iter().enumerate() {
            unsafe { *spill.add(i) = *v };
        }
    }
    unsafe { mana_call_fun(ctx, x[0], x[1], x[2], x[3], x[4], code) }
}

/// `a` has at most `INLINE_ARGS` elements.
pub(crate) unsafe fn call_export(ctx: *mut ProcCtx, code: CCode, a: &[u64]) -> u64 {
    type C = *mut ProcCtx;
    let code = code.0;
    match a.len() {
        0 => std::mem::transmute::<usize, extern "C" fn(C) -> u64>(code)(ctx),
        1 => std::mem::transmute::<usize, extern "C" fn(C, u64) -> u64>(code)(ctx, a[0]),
        2 => std::mem::transmute::<usize, extern "C" fn(C, u64, u64) -> u64>(code)(ctx, a[0], a[1]),
        3 => std::mem::transmute::<usize, extern "C" fn(C, u64, u64, u64) -> u64>(code)(
            ctx, a[0], a[1], a[2],
        ),
        4 => std::mem::transmute::<usize, extern "C" fn(C, u64, u64, u64, u64) -> u64>(code)(
            ctx, a[0], a[1], a[2], a[3],
        ),
        5 => std::mem::transmute::<usize, extern "C" fn(C, u64, u64, u64, u64, u64) -> u64>(code)(
            ctx, a[0], a[1], a[2], a[3], a[4],
        ),
        6 => std::mem::transmute::<usize, extern "C" fn(C, u64, u64, u64, u64, u64, u64) -> u64>(
            code,
        )(ctx, a[0], a[1], a[2], a[3], a[4], a[5]),
        7 => {
            std::mem::transmute::<usize, extern "C" fn(C, u64, u64, u64, u64, u64, u64, u64) -> u64>(
                code,
            )(ctx, a[0], a[1], a[2], a[3], a[4], a[5], a[6])
        }
        8 => std::mem::transmute::<
            usize,
            extern "C" fn(C, u64, u64, u64, u64, u64, u64, u64, u64) -> u64,
        >(code)(ctx, a[0], a[1], a[2], a[3], a[4], a[5], a[6], a[7]),
        n => unreachable!("call_export with {n} arguments"),
    }
}

/// Calls with more arguments than this go through `apply_wide`.
const INLINE_ARGS: usize = 8;

/// The first `INLINE_ARGS` elements of a proper list, and its length.
fn unpack_args(list: u64) -> Result<([u64; INLINE_ARGS], usize), ()> {
    let mut v = [0u64; INLINE_ARGS];
    let n = unpack_into(list, &mut v)?;
    Ok((v, n))
}

fn unpack_into(list: u64, out: &mut [u64]) -> Result<usize, ()> {
    let mut n = 0;
    let mut cur = list;
    while cur != NIL {
        if cur & TAG_MASK != TAG_CONS {
            return Err(());
        }
        let p = (cur & !TAG_MASK) as *const u64;
        unsafe {
            if let Some(slot) = out.get_mut(n) {
                *slot = *p;
            }
            cur = *p.add(1);
        }
        n += 1;
    }
    Ok(n)
}

/// Not inlined: a frame of `apply_wide` holds `MAX_ARITY` words.
#[inline(never)]
unsafe fn apply_wide(ctx: *mut ProcCtx, code: FunCode, args: u64, fun_term: u64) -> u64 {
    let mut argv = [0u64; MAX_ARITY];
    let n = unpack_into(args, &mut argv).expect("proper argument list");
    unsafe { call_fun_code(ctx, code, &argv[..n], fun_term) }
}

pub(crate) fn raise_undef(ctx: &mut ProcCtx) -> u64 {
    ctx.exc_class = atom_error();
    ctx.exc_reason = known().undef;
    EXC_SENTINEL
}

#[no_mangle]
pub extern "C" fn mana_rt_apply3(ctx: *mut ProcCtx, m: u64, f: u64, args: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if m & TAG_MASK != TAG_ATOM || f & TAG_MASK != TAG_ATOM {
        return raise_badarg(ctx);
    }
    let Ok((argv, n)) = unpack_args(args) else {
        if std::env::var_os("MANA_DEBUG_BADARG").is_some() {
            eprintln!(
                "mana: apply3 bad args list for {}:{} (args {:#x})",
                String::from_utf8_lossy(atom_bytes(m)),
                String::from_utf8_lossy(atom_bytes(f)),
                args
            );
        }
        return raise_badarg(ctx);
    };
    let Some(export) = exports().get(&(m, f, n as u64)) else {
        if atom_bytes(f) == b"module_info" && module_is_compiled(m) {
            if n == 0 {
                return module_info_all(ctx, m);
            }
            if n == 1 {
                return module_info_item(ctx, m, argv[0]);
            }
        }
        let native = is_bif_module(atom_bytes(m));
        if native || std::env::var_os("MANA_DEBUG_UNDEF").is_some() {
            eprintln!(
                "mana: undef {}:{}/{}{}",
                String::from_utf8_lossy(atom_bytes(m)),
                String::from_utf8_lossy(atom_bytes(f)),
                n,
                if native {
                    " (the compiler does not support it, or no code names it)"
                } else {
                    ""
                }
            );
        }
        raise_undef(ctx);
        note_undef(ctx, m, f, args);
        return EXC_SENTINEL;
    };
    if n > INLINE_ARGS {
        return unsafe { apply_wide(ctx, export.fun_code, args, NIL) };
    }
    unsafe { call_export(ctx, export.c_code, &argv[..n]) }
}

fn module_info_all(ctx: &mut ProcCtx, m: u64) -> u64 {
    let mut roots = Roots::new(ctx);
    let list = roots.push(NIL);
    for name in [&b"compile"[..], b"attributes", b"exports", b"module"] {
        let item = atom_intern(name);
        let value = module_info_item(roots.ctx, m, item);
        let value = roots.push(value);
        let t = alloc_nursery(roots.ctx, 3);
        unsafe {
            *t = (2 << 8) | KIND_TUPLE;
            *t.add(1) = item;
            *t.add(2) = roots.get(value);
        }
        roots.truncate(value);
        roots.prepend(list, t as u64);
    }
    roots.get(list)
}

pub(crate) fn module_info_item(ctx: &mut ProcCtx, m: u64, item: u64) -> u64 {
    if item & TAG_MASK != TAG_ATOM {
        return raise_badarg(ctx);
    }
    match atom_bytes(item) {
        b"module" => m,
        b"attributes" => attributes_of(m),
        b"functions" | b"exports" => {
            let mut fs: Vec<(u64, u64)> = export_table()
                .keys()
                .filter(|(km, _, _)| *km == m)
                .map(|(_, kf, ka)| (*kf, *ka))
                .collect();
            // The export table leaves them out, because this file defines them.
            let info = atom_intern(b"module_info");
            fs.retain(|&(f, _)| f != info);
            fs.extend([(info, 0), (info, 1)]);
            fs.sort_by(|a, b| atom_bytes(a.0).cmp(atom_bytes(b.0)).then(a.1.cmp(&b.1)));
            let saved = ctx.roots_head;
            let mut fr = [0u64, 2, NIL, 0];
            fr[0] = saved;
            ctx.roots_head = fr.as_mut_ptr() as u64;
            for &(f, a) in fs.iter().rev() {
                let t = alloc_nursery(ctx, 3);
                unsafe {
                    *t = (2 << 8) | KIND_TUPLE;
                    *t.add(1) = f;
                    *t.add(2) = (a << 3) | TAG_SMALL;
                }
                fr[3] = t as u64;
                let cell = alloc_nursery(ctx, 2);
                unsafe {
                    *cell = fr[3];
                    *cell.add(1) = fr[2];
                }
                fr[2] = cell as u64 | TAG_CONS;
            }
            ctx.roots_head = saved;
            fr[2]
        }
        // The binary does not keep the compile options, the hash or the NIFs.
        b"compile" | b"md5" | b"native" | b"nifs" => NIL,
        _ => raise_badarg(ctx),
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_get_module_info_all(ctx: *mut ProcCtx, m: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if m & TAG_MASK != TAG_ATOM {
        return raise_badarg(ctx);
    }
    module_info_all(ctx, m)
}

#[no_mangle]
pub extern "C" fn mana_rt_get_module_info(ctx: *mut ProcCtx, m: u64, item: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if m & TAG_MASK != TAG_ATOM {
        return raise_badarg(ctx);
    }
    module_info_item(ctx, m, item)
}

#[no_mangle]
pub extern "C" fn mana_rt_apply_fun(ctx: *mut ProcCtx, fun: u64, args: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Ok((argv, n)) = unpack_args(args) else {
        return raise_badarg(ctx);
    };
    if n > INLINE_ARGS {
        return match fun_arity(fun) {
            Some(arity) if arity == n => unsafe {
                apply_wide(ctx, FunCode::of_fun(fun), args, fun)
            },
            Some(_) => raise_badarity(ctx, fun, args),
            None => raise_pair(ctx, atom_intern(b"badfun"), fun),
        };
    }
    apply_fun(ctx, fun, &argv[..n])
}

/// The arity of `fun`, or `None` if it is not a fun.
pub(crate) fn fun_arity(fun: u64) -> Option<usize> {
    if fun & TAG_MASK != TAG_BOXED || fun == 0 {
        return None;
    }
    let header = unsafe { *(fun as *const u64) };
    (header & 0xff == KIND_FUN).then_some((header >> 8) as usize & 0xff)
}

/// The result of `is_function/2` for an arity that no compiled fun has.
#[no_mangle]
pub extern "C" fn mana_rt_unused_arity(ctx: *mut ProcCtx, arity: u64) -> u64 {
    match int_mag(arity) {
        Some((false, _)) => known().false_a,
        _ => raise_badarg(unsafe { &mut *ctx }),
    }
}

/// `erlang:raise/3`. An invalid argument is not an exception: the result is
/// the atom badarg.
#[no_mangle]
pub extern "C" fn mana_rt_raise(ctx: *mut ProcCtx, class: u64, reason: u64, trace: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let valid_class =
        class & TAG_MASK == TAG_ATOM && matches!(atom_bytes(class), b"error" | b"exit" | b"throw");
    if !valid_class || !is_stacktrace(trace) {
        return known().badarg;
    }
    ctx.exc_class = class;
    ctx.exc_reason = reason;
    EXC_SENTINEL
}

/// The same test as `raise_3` in the BEAM runtime. It does not look at the
/// arity or the arguments of an entry.
fn is_stacktrace(mut trace: u64) -> bool {
    let is_atom = |t: u64| t & TAG_MASK == TAG_ATOM;
    while trace & TAG_MASK == TAG_CONS {
        let cell = (trace & !TAG_MASK) as *const u64;
        let (entry, next) = unsafe { (*cell, *cell.add(1)) };
        let Some(entry) = tuple_elems(entry) else {
            return false;
        };
        let location = match *entry {
            [fun, _] if fun_arity(fun).is_some() => NIL,
            [fun, _, location] if fun_arity(fun).is_some() => location,
            [m, f, _] if is_atom(m) && is_atom(f) => NIL,
            [m, f, _, location] if is_atom(m) && is_atom(f) => location,
            _ => return false,
        };
        if location != NIL && location & TAG_MASK != TAG_CONS {
            return false;
        }
        trace = next;
    }
    trace == NIL
}

pub(crate) fn apply_fun(ctx: &mut ProcCtx, fun: u64, args: &[u64]) -> u64 {
    if fun_arity(fun) != Some(args.len()) {
        return raise_bad_fun(ctx, fun, args);
    }
    unsafe { call_fun_code(ctx, FunCode::of_fun(fun), args, fun) }
}

/// Raises `{badfun, Fun}` or `{badarity, {Fun, Args}}`.
fn raise_bad_fun(ctx: &mut ProcCtx, fun: u64, args: &[u64]) -> u64 {
    if fun_arity(fun).is_none() {
        return raise_pair(ctx, atom_intern(b"badfun"), fun);
    }
    let mut roots = Roots::new(ctx);
    let fun = roots.push(fun);
    for &a in args {
        roots.push(a);
    }
    let list = roots.push(NIL);
    for i in (0..args.len()).rev() {
        let cell = roots.cons(fun + 1 + i, list);
        roots.set(list, cell);
    }
    let (fun, list) = (roots.get(fun), roots.get(list));
    raise_badarity(roots.ctx, fun, list)
}

fn raise_badarity(ctx: &mut ProcCtx, fun: u64, list: u64) -> u64 {
    let mut roots = Roots::new(ctx);
    let [fun, list] = [fun, list].map(|t| roots.push(t));
    let p = alloc_nursery(roots.ctx, 6);
    unsafe {
        *p = (2 << 8) | KIND_TUPLE;
        *p.add(1) = atom_intern(b"badarity");
        *p.add(2) = p.add(3) as u64;
        *p.add(3) = (2 << 8) | KIND_TUPLE;
        *p.add(4) = roots.get(fun);
        *p.add(5) = roots.get(list);
    }
    roots.ctx.exc_class = atom_error();
    roots.ctx.exc_reason = p as u64;
    EXC_SENTINEL
}

/// Raises the error of a call that found no code for `nargs` arguments. The
/// arguments and the fun arrive as for the call itself.
#[no_mangle]
pub extern "C" fn mana_rt_bad_fun(
    ctx: *mut ProcCtx,
    x0: u64,
    x1: u64,
    x2: u64,
    x3: u64,
    x4: u64,
    nargs: u64,
) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let regs: [u64; NREG] = [x0, x1, x2, x3, x4];
    let n = nargs as usize + 1;
    let mut argv = if n <= NREG {
        regs[..n].to_vec()
    } else {
        let spilled = unsafe { std::slice::from_raw_parts(ctx.argv_spill, n - (NREG - 1)) };
        [&regs[..NREG - 1], spilled].concat()
    };
    let fun = argv.pop().unwrap();
    raise_bad_fun(ctx, fun, &argv)
}

/// The length of a proper list of at most `max` elements.
pub(crate) fn proper_list_len(list: u64, max: usize) -> Option<usize> {
    let mut n = 0;
    let mut cur = list;
    while cur & TAG_MASK == TAG_CONS && n < max {
        cur = unsafe { *((cur & !TAG_MASK) as *const u64).add(1) };
        n += 1;
    }
    (cur == NIL).then_some(n)
}

/// Leaves the elements of `list` and then `fun` where a tail call of a fun with
/// these arguments finds them. Returns the number of elements, or `None` if the
/// list is improper or too long. Nothing collects before the call, so the
/// terms need no roots.
fn stage_args(ctx: &ProcCtx, list: u64, fun: u64) -> Option<usize> {
    let n = proper_list_len(list, ARGV_SPILL_WORDS)?;
    let regs = if n < NREG { n + 1 } else { NREG - 1 };
    let mut cur = list;
    for i in 0..=n {
        let mut v = fun;
        if i < n {
            let p = (cur & !TAG_MASK) as *const u64;
            unsafe {
                v = *p;
                cur = *p.add(1);
            }
        }
        let word = if i < regs {
            ARGV_REGS as usize + i
        } else {
            i - regs
        };
        unsafe { *ctx.argv_spill.add(word) = v };
    }
    Some(n)
}

/// The code for a tail call of `m:f`, or 0. It takes the arguments and an
/// unused closure.
#[no_mangle]
pub extern "C" fn mana_rt_export_code(m: u64, f: u64, nargs: u64) -> u64 {
    exports()
        .get(&(m, f, nargs))
        .map_or(0, |e| e.fun_code.0 as u64)
}

/// Stages the arguments for a tail call of `m:f` and returns its code. After a
/// 0, `mana_rt_apply3` makes the call or raises.
#[no_mangle]
pub extern "C" fn mana_rt_apply3_code(ctx: *mut ProcCtx, m: u64, f: u64, args: u64) -> u64 {
    match stage_args(unsafe { &*ctx }, args, NIL) {
        Some(n) => mana_rt_export_code(m, f, n as u64),
        None => 0,
    }
}

/// As `mana_rt_apply3_code`, for a fun and `mana_rt_apply_fun`.
#[no_mangle]
pub extern "C" fn mana_rt_apply_fun_code(ctx: *mut ProcCtx, fun: u64, args: u64) -> u64 {
    match stage_args(unsafe { &*ctx }, args, fun) {
        Some(n) if fun_arity(fun) == Some(n) => unsafe { FunCode::of_fun(fun) }.0 as u64,
        _ => 0,
    }
}

pub(crate) fn module_is_compiled(m: u64) -> bool {
    if m & TAG_MASK == TAG_ATOM && is_bif_module(atom_bytes(m)) {
        return true;
    }
    static MODULES: std::sync::OnceLock<rustc_hash::FxHashSet<u64>> = std::sync::OnceLock::new();
    MODULES
        .get_or_init(|| export_table().keys().map(|&(em, _, _)| em).collect())
        .contains(&m)
}

pub(crate) fn is_bif_module(name: &[u8]) -> bool {
    BIF_MODULES.iter().any(|m| m.as_bytes() == name)
}

#[no_mangle]
pub extern "C" fn mana_rt_module_loaded(ctx: *mut ProcCtx, m: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if m & TAG_MASK != TAG_ATOM {
        return raise_badarg(ctx);
    }
    if module_is_compiled(m) {
        known().true_a
    } else {
        known().false_a
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_code_is_loaded(ctx: *mut ProcCtx, m: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if m & TAG_MASK != TAG_ATOM {
        return raise_badarg(ctx);
    }
    if !module_is_compiled(m) {
        return known().false_a;
    }
    let saved = ctx.roots_head;
    let mut fr = [0u64, 1, NIL];
    fr[0] = saved;
    ctx.roots_head = fr.as_mut_ptr() as u64;
    for &b in b"native".iter().rev() {
        let cell = alloc_nursery(ctx, 2);
        unsafe {
            *cell = ((b as u64) << 3) | TAG_SMALL;
            *cell.add(1) = fr[2];
        }
        fr[2] = cell as u64 | TAG_CONS;
    }
    let t = alloc_nursery(ctx, 3);
    unsafe {
        *t = (2 << 8) | KIND_TUPLE;
        *t.add(1) = atom_intern(b"file");
        *t.add(2) = fr[2];
    }
    ctx.roots_head = saved;
    t as u64
}

/// The modules that the emulator of BEAM holds. They have no beam file.
const PRELOADED: &[&[u8]] = &[
    b"atomics",
    b"counters",
    b"erl_init",
    b"erl_prim_loader",
    b"erl_tracer",
    b"erlang",
    b"erts_code_purger",
    b"erts_dirty_process_signal_handler",
    b"erts_internal",
    b"erts_literal_area_collector",
    b"erts_trace_cleaner",
    b"init",
    b"persistent_term",
    b"prim_buffer",
    b"prim_eval",
    b"prim_file",
    b"prim_inet",
    b"prim_net",
    b"prim_socket",
    b"prim_zip",
    b"socket_registry",
    b"zlib",
];

/// The other modules have the file of `code:is_loaded/1`.
#[no_mangle]
pub extern "C" fn mana_rt_code_which(ctx: *mut ProcCtx, m: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if m & TAG_MASK != TAG_ATOM {
        return raise_atom(ctx, b"function_clause");
    }
    if !module_is_compiled(m) {
        atom_intern(b"non_existing")
    } else if PRELOADED.contains(&atom_bytes(m)) {
        atom_intern(b"preloaded")
    } else {
        bytes_to_charlist(ctx, b"native")
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_code_app_dir(ctx: *mut ProcCtx, app: u64, is_priv: u64) -> u64 {
    let ctxr = unsafe { &mut *ctx };
    if app & TAG_MASK != TAG_ATOM {
        return raise_badarg(ctxr);
    }
    let Some(dir) = app_dir(ctxr, app) else {
        let reason = [atom_error(), atom_intern(b"bad_name")].map(Promoted::immediate);
        return shared_tuple(ctxr, &reason).term();
    };
    let mut bytes = bin_bytes(ctxr, dir).to_vec();
    if is_priv != 0 {
        bytes.extend_from_slice(b"/priv");
    }
    bytes_to_charlist(ctxr, &bytes)
}

#[no_mangle]
pub extern "C" fn mana_rt_code_ensure_modules_loaded(ctx: *mut ProcCtx, mods: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let mut missing = Vec::new();
    let mut cur = mods;
    while cur != NIL {
        if cur & TAG_MASK != TAG_CONS {
            return raise_badarg(ctx);
        }
        let p = (cur & !TAG_MASK) as *const u64;
        let m = unsafe { *p };
        cur = unsafe { *p.add(1) };
        if m & TAG_MASK != TAG_ATOM {
            return raise_badarg(ctx);
        }
        if !module_is_compiled(m) {
            missing.push(m);
        }
    }
    if missing.is_empty() {
        return known().ok;
    }
    let mut roots = Roots::new(ctx);
    let list = roots.push(NIL);
    for &m in missing.iter().rev() {
        let pair = shared_tuple(roots.ctx, &[m, known().nofile].map(Promoted::immediate));
        roots.prepend(list, pair.term());
    }
    let t = alloc_nursery(roots.ctx, 3);
    unsafe {
        *t = (2 << 8) | KIND_TUPLE;
        *t.add(1) = atom_error();
        *t.add(2) = roots.get(list);
    }
    t as u64
}

#[no_mangle]
pub extern "C" fn mana_rt_code_ensure_loaded(ctx: *mut ProcCtx, m: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if m & TAG_MASK != TAG_ATOM {
        return raise_badarg(ctx);
    }
    let (tag, val) = if module_is_compiled(m) {
        (known().module, m)
    } else {
        (atom_error(), known().nofile)
    };
    shared_tuple(ctx, &[tag, val].map(Promoted::immediate)).term()
}

#[no_mangle]
pub extern "C" fn mana_rt_function_exported(ctx: *mut ProcCtx, m: u64, f: u64, a: u64) -> u64 {
    if m & TAG_MASK != TAG_ATOM || f & TAG_MASK != TAG_ATOM || a & TAG_MASK != TAG_SMALL {
        return raise_badarg(unsafe { &mut *ctx });
    }
    let arity = (a as i64 >> 3) as u64;
    let module_info = arity <= 1
        && atom_bytes(f) == b"module_info"
        && (module_is_compiled(m) || is_bif_module(atom_bytes(m)));
    if module_info || export_table().contains_key(&(m, f, arity)) {
        known().true_a
    } else {
        known().false_a
    }
}

extern "C" {
    static mana_fun_undef: u8;
}

pub(crate) fn make_fun_undef_code() -> FunCode {
    FunCode(&raw const mana_fun_undef as usize)
}

#[no_mangle]
pub extern "C" fn mana_rt_make_fun(ctx: *mut ProcCtx, m: u64, f: u64, arity: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if m & TAG_MASK != TAG_ATOM || f & TAG_MASK != TAG_ATOM || arity & TAG_MASK != TAG_SMALL {
        return raise_badarg(ctx);
    }
    let a = (arity as i64 >> 3) as u64;
    if a > MAX_ARITY as u64 {
        return raise_badarg(ctx);
    }
    let code = exports()
        .get(&(m, f, a))
        .map(|e| e.fun_code)
        .unwrap_or_else(|| {
            if std::env::var_os("MANA_DEBUG_UNDEF").is_some() {
                eprintln!(
                    "mana: make_fun miss {}:{}/{}",
                    String::from_utf8_lossy(atom_bytes(m)),
                    String::from_utf8_lossy(atom_bytes(f)),
                    a
                );
            }
            make_fun_undef_code()
        });
    let p = alloc_nursery(ctx, 4);
    unsafe {
        *p = FUN_EXTERNAL | (2 << 16) | (a << 8) | KIND_FUN;
        *p.add(1) = code.0 as u64;
        *p.add(2) = m;
        *p.add(3) = f;
    }
    p as u64
}

/// The module and the name of a `fun M:F/A`.
pub(crate) fn external_fun(fun: u64) -> Option<(u64, u64)> {
    let p = fun as *const u64;
    unsafe { (*p & FUN_EXTERNAL != 0).then(|| (*p.add(2), *p.add(3))) }
}
