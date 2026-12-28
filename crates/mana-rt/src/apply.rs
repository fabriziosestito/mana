use super::*;

extern "C" {
    #[cfg_attr(
        target_os = "macos",
        link_name = "\u{1}section$start$__DATA$mana_behaviours"
    )]
    static __start_mana_behaviours: u64;
    #[cfg_attr(
        target_os = "macos",
        link_name = "\u{1}section$end$__DATA$mana_behaviours"
    )]
    static __stop_mana_behaviours: u64;
}

pub(crate) fn behaviours_of(m: u64) -> Vec<u64> {
    let mut out = Vec::new();
    unsafe {
        let start = &raw const __start_mana_behaviours;
        let stop = &raw const __stop_mana_behaviours;
        let n = (stop as usize - start as usize) / 16;
        for i in 0..n {
            let e = start.add(2 * i);
            if *e | TAG_ATOM == m && *e.add(1) != *e {
                out.push(*e.add(1) | TAG_ATOM);
            }
        }
    }
    out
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

pub(crate) struct Export {
    pub(crate) c_code: usize,
    pub(crate) fun_code: usize,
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
                            c_code: c_code as usize,
                            fun_code: fun_code as usize,
                        },
                    );
                }
            }
        }
        map
    })
}

pub(crate) fn export_table() -> &'static rustc_hash::FxHashMap<(u64, u64, u64), usize> {
    static TABLE: std::sync::OnceLock<rustc_hash::FxHashMap<(u64, u64, u64), usize>> =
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
        code: usize,
    ) -> u64;
}

pub(crate) unsafe fn call_fun_code(
    ctx: *mut ProcCtx,
    code: usize,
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

pub(crate) unsafe fn call_dynamic(
    ctx: *mut ProcCtx,
    code: usize,
    argv: &[u64],
    fun_term: u64,
) -> Option<u64> {
    if fun_term != 0 {
        return Some(unsafe { call_fun_code(ctx, code, argv, fun_term) });
    }
    type C = *mut ProcCtx;
    let a = argv;
    let r = match (a.len(), fun_term != 0) {
        (0, false) => std::mem::transmute::<usize, extern "C" fn(C) -> u64>(code)(ctx),
        (1, false) => std::mem::transmute::<usize, extern "C" fn(C, u64) -> u64>(code)(ctx, a[0]),
        (2, false) => {
            std::mem::transmute::<usize, extern "C" fn(C, u64, u64) -> u64>(code)(ctx, a[0], a[1])
        }
        (3, false) => std::mem::transmute::<usize, extern "C" fn(C, u64, u64, u64) -> u64>(code)(
            ctx, a[0], a[1], a[2],
        ),
        (4, false) => std::mem::transmute::<usize, extern "C" fn(C, u64, u64, u64, u64) -> u64>(
            code,
        )(ctx, a[0], a[1], a[2], a[3]),
        (5, false) => {
            std::mem::transmute::<usize, extern "C" fn(C, u64, u64, u64, u64, u64) -> u64>(code)(
                ctx, a[0], a[1], a[2], a[3], a[4],
            )
        }
        (6, false) => std::mem::transmute::<
            usize,
            extern "C" fn(C, u64, u64, u64, u64, u64, u64) -> u64,
        >(code)(ctx, a[0], a[1], a[2], a[3], a[4], a[5]),
        (7, false) => std::mem::transmute::<
            usize,
            extern "C" fn(C, u64, u64, u64, u64, u64, u64, u64) -> u64,
        >(code)(ctx, a[0], a[1], a[2], a[3], a[4], a[5], a[6]),
        (8, false) => std::mem::transmute::<
            usize,
            extern "C" fn(C, u64, u64, u64, u64, u64, u64, u64, u64) -> u64,
        >(code)(ctx, a[0], a[1], a[2], a[3], a[4], a[5], a[6], a[7]),
        (0, true) => {
            std::mem::transmute::<usize, extern "C" fn(C, u64) -> u64>(code)(ctx, fun_term)
        }
        (1, true) => std::mem::transmute::<usize, extern "C" fn(C, u64, u64) -> u64>(code)(
            ctx, a[0], fun_term,
        ),
        (2, true) => std::mem::transmute::<usize, extern "C" fn(C, u64, u64, u64) -> u64>(code)(
            ctx, a[0], a[1], fun_term,
        ),
        (3, true) => std::mem::transmute::<usize, extern "C" fn(C, u64, u64, u64, u64) -> u64>(
            code,
        )(ctx, a[0], a[1], a[2], fun_term),
        (4, true) => {
            std::mem::transmute::<usize, extern "C" fn(C, u64, u64, u64, u64, u64) -> u64>(code)(
                ctx, a[0], a[1], a[2], a[3], fun_term,
            )
        }
        (5, true) => std::mem::transmute::<
            usize,
            extern "C" fn(C, u64, u64, u64, u64, u64, u64) -> u64,
        >(code)(ctx, a[0], a[1], a[2], a[3], a[4], fun_term),
        (6, true) => std::mem::transmute::<
            usize,
            extern "C" fn(C, u64, u64, u64, u64, u64, u64, u64) -> u64,
        >(code)(ctx, a[0], a[1], a[2], a[3], a[4], a[5], fun_term),
        (7, true) => std::mem::transmute::<
            usize,
            extern "C" fn(C, u64, u64, u64, u64, u64, u64, u64, u64) -> u64,
        >(code)(ctx, a[0], a[1], a[2], a[3], a[4], a[5], a[6], fun_term),
        (8, true) => std::mem::transmute::<
            usize,
            extern "C" fn(C, u64, u64, u64, u64, u64, u64, u64, u64, u64) -> u64,
        >(code)(
            ctx, a[0], a[1], a[2], a[3], a[4], a[5], a[6], a[7], fun_term,
        ),
        _ => return None,
    };
    Some(r)
}

pub(crate) fn unpack_args(list: u64) -> Result<([u64; 8], usize), ()> {
    let mut v = [0u64; 8];
    let mut n = 0;
    let mut cur = list;
    while cur != NIL {
        if cur & TAG_MASK != TAG_CONS || n == 8 {
            return Err(());
        }
        let p = (cur & !TAG_MASK) as *const u64;
        unsafe {
            v[n] = *p;
            cur = *p.add(1);
        }
        n += 1;
    }
    Ok((v, n))
}

pub(crate) fn raise_undef(ctx: &mut ProcCtx) -> u64 {
    ctx.exc_class = atom_error();
    ctx.exc_reason = known().undef;
    EXC_SENTINEL
}

/// Arities above 8 are TODO(apply-arity).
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
    let Some(&code) = export_table().get(&(m, f, n as u64)) else {
        if atom_bytes(m) == b"erlang" {
            match (atom_bytes(f), n) {
                (b"error", 1) | (b"exit", 1) | (b"throw", 1) => {
                    let class = match atom_bytes(f) {
                        b"error" => atom_error(),
                        b"exit" => find_atom("exit").expect("exit atom"),
                        _ => find_atom("throw").expect("throw atom"),
                    };
                    ctx.exc_class = class;
                    ctx.exc_reason = argv[0];
                    return EXC_SENTINEL;
                }
                (b"apply", 3) => return mana_rt_apply3(ctx, argv[0], argv[1], argv[2]),
                (b"apply", 2) => return mana_rt_apply_fun(ctx, argv[0], argv[1]),
                (b"send", 2) | (b"!", 2) => {
                    mana_rt_send(ctx, argv[0], argv[1]);
                    return argv[1];
                }
                (b"self", 0) => return make_pid(ctx.current),
                _ => {}
            }
        }
        if atom_bytes(f) == b"module_info" && module_is_compiled(m) {
            if n == 0 {
                return NIL;
            }
            if n == 1 {
                return module_info_item(ctx, m, argv[0]);
            }
        }
        if std::env::var_os("MANA_DEBUG_UNDEF").is_some() {
            eprintln!(
                "mana: undef {}:{}/{}",
                String::from_utf8_lossy(atom_bytes(m)),
                String::from_utf8_lossy(atom_bytes(f)),
                n
            );
        }
        return raise_undef(ctx);
    };
    unsafe { call_dynamic(ctx, code, &argv[..n], 0).unwrap_or_else(|| raise_undef(ctx)) }
}

pub(crate) fn module_info_item(ctx: &mut ProcCtx, m: u64, item: u64) -> u64 {
    match atom_bytes(item) {
        b"module" => m,
        b"attributes" => {
            let bs = behaviours_of(m);
            let saved = ctx.roots_head;
            let mut fr = [0u64, 2, NIL, 0];
            fr[0] = saved;
            ctx.roots_head = fr.as_ptr() as u64;
            for &b in bs.iter().rev() {
                let inner = alloc_nursery(ctx, 2);
                unsafe {
                    *inner = b;
                    *inner.add(1) = NIL;
                }
                let t = alloc_nursery(ctx, 3);
                unsafe {
                    *t = (2 << 8) | KIND_TUPLE;
                    *t.add(1) = atom_intern(b"behaviour");
                    *t.add(2) = inner as u64 | TAG_CONS;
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
        b"functions" | b"exports" => {
            let mut fs: Vec<(u64, u64)> = export_table()
                .keys()
                .filter(|(km, _, _)| *km == m)
                .map(|(_, kf, ka)| (*kf, *ka))
                .collect();
            fs.sort_by(|a, b| atom_bytes(a.0).cmp(atom_bytes(b.0)).then(a.1.cmp(&b.1)));
            let saved = ctx.roots_head;
            let mut fr = [0u64, 2, NIL, 0];
            fr[0] = saved;
            ctx.roots_head = fr.as_ptr() as u64;
            for &(f, a) in fs.iter().rev() {
                let t = alloc_nursery(ctx, 3);
                unsafe {
                    *t = (2 << 8) | KIND_TUPLE;
                    *t.add(1) = f;
                    *t.add(2) = ((a << 3) as u64) | TAG_SMALL;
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
        _ => NIL,
    }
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
    if fun & TAG_MASK != TAG_BOXED || fun == 0 {
        return raise_badarg(ctx);
    }
    let header = unsafe { *(fun as *const u64) };
    if header & 0xff != KIND_FUN || (header >> 8) & 0xff != n as u64 {
        // A wrong kind or arity raises a bare badarg. A badarity tuple
        // carries a stacktrace-shaped payload that the runtime does not
        // build. TODO(stacktraces) tracks this.
        return raise_badarg(ctx);
    }
    let code = unsafe { *(fun as *const u64).add(1) } as usize;
    unsafe { call_dynamic(ctx, code, &argv[..n], fun).unwrap_or_else(|| raise_badarg(ctx)) }
}

pub(crate) fn module_is_compiled(m: u64) -> bool {
    if m & TAG_MASK == TAG_ATOM && is_cut_module(atom_bytes(m)) {
        return true;
    }
    static MODULES: std::sync::OnceLock<rustc_hash::FxHashSet<u64>> = std::sync::OnceLock::new();
    MODULES
        .get_or_init(|| export_table().keys().map(|&(em, _, _)| em).collect())
        .contains(&m)
}

pub(crate) fn is_cut_module(name: &[u8]) -> bool {
    matches!(
        name,
        b"erlang"
            | b"maps"
            | b"io"
            | b"unicode"
            | b"persistent_term"
            | b"code"
            | b"logger"
            | b"ets"
            | b"application"
            | b"prim_file"
            | b"file"
            | b"math"
            | b"re"
            | b"timer"
            | b"gen_tcp"
            | b"inet"
            | b"crypto"
            | b"erts_internal"
            | b"elixir_erl"
            | b"erl_eval"
            | b"beam_lib"
            | b"global"
            | b"global_group"
            | b"net_kernel"
            | b"init"
            | b"zlib"
    )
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
    ctx.roots_head = fr.as_ptr() as u64;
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

#[no_mangle]
pub extern "C" fn mana_rt_code_app_dir(ctx: *mut ProcCtx, app: u64, is_priv: u64) -> u64 {
    let ctxr = unsafe { &mut *ctx };
    if app & TAG_MASK != TAG_ATOM {
        return raise_badarg(ctxr);
    }
    let tab = atom_intern(b"mana_app_dirs");
    let miss = known().undefined;
    let hit = mana_rt_app_get_env(ctx, tab, app, miss, 1);
    let ctxr = unsafe { &mut *ctx };
    if hit == known().undefined {
        let t = alloc_nursery(ctxr, 3);
        unsafe {
            *t = (2 << 8) | KIND_TUPLE;
            *t.add(1) = atom_error();
            *t.add(2) = atom_intern(b"bad_name");
        }
        return t as u64;
    }
    let dir = unsafe { *((hit & !TAG_MASK) as *const u64).add(2) };
    let mut bytes = bin_bytes(dir).to_vec();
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
        let pair = shared_tuple(roots.ctx, &[m, known().nofile]);
        roots.prepend(list, pair);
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
    let p = alloc_space(3);
    ctx.global.eternal.lock().push((p as usize, false));
    unsafe {
        *p = (2 << 8) | KIND_TUPLE;
        *p.add(1) = tag;
        *p.add(2) = val;
    }
    p as u64
}

#[no_mangle]
pub extern "C" fn mana_rt_function_exported(_ctx: *mut ProcCtx, m: u64, f: u64, a: u64) -> u64 {
    if a & TAG_MASK != TAG_SMALL {
        return known().false_a;
    }
    let arity = (a as i64 >> 3) as u64;
    if export_table().contains_key(&(m, f, arity)) {
        known().true_a
    } else {
        known().false_a
    }
}

extern "C" {
    static mana_fun_undef: u8;
}

pub(crate) fn make_fun_undef_code() -> usize {
    &raw const mana_fun_undef as usize
}

#[no_mangle]
pub extern "C" fn mana_rt_make_fun(ctx: *mut ProcCtx, m: u64, f: u64, arity: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if m & TAG_MASK != TAG_ATOM || f & TAG_MASK != TAG_ATOM || arity & TAG_MASK != TAG_SMALL {
        return raise_badarg(ctx);
    }
    let a = (arity as i64 >> 3) as u64;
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
    let p = alloc_nursery(ctx, 2);
    unsafe {
        *p = (a << 8) | KIND_FUN;
        *p.add(1) = code as u64;
    }
    p as u64
}
