use super::*;
use std::collections::{BTreeMap, HashMap};
use std::os::unix::ffi::OsStringExt;

/// The variables that Erlang code reads and that ports pass on. As on BEAM, a
/// change does not reach the environment of the C libraries.
pub(crate) fn os_env() -> std::sync::MutexGuard<'static, BTreeMap<Vec<u8>, Vec<u8>>> {
    static ENV: std::sync::LazyLock<std::sync::Mutex<BTreeMap<Vec<u8>, Vec<u8>>>> =
        std::sync::LazyLock::new(|| {
            let vars = std::env::vars_os().map(|(k, v)| (k.into_vec(), v.into_vec()));
            std::sync::Mutex::new(vars.collect())
        });
    ENV.lock().unwrap()
}

/// The bytes of a charlist that can cross the system interface.
pub(crate) fn env_text(t: u64) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    let is_list = t == NIL || t & TAG_MASK == TAG_CONS;
    (is_list && chardata_flatten(t, &mut bytes).is_ok() && !bytes.contains(&0)).then_some(bytes)
}

#[no_mangle]
pub extern "C" fn mana_rt_os_getenv(ctx: *mut ProcCtx, name: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some(name) = env_text(name) else {
        return raise_badarg(ctx);
    };
    let value = os_env().get(&name).cloned();
    match value {
        Some(v) => os_text_to_list(ctx, &v),
        None => known().false_a,
    }
}

/// Unsets the variable when `value` is 0.
#[no_mangle]
pub extern "C" fn mana_rt_os_putenv(ctx: *mut ProcCtx, name: u64, value: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some(name) = env_text(name).filter(|n| !n.contains(&b'=')) else {
        return raise_badarg(ctx);
    };
    if value == 0 {
        os_env().remove(&name);
        return known().true_a;
    }
    let Some(value) = env_text(value) else {
        return raise_badarg(ctx);
    };
    os_env().insert(name, value);
    known().true_a
}

#[no_mangle]
pub extern "C" fn mana_rt_os_env(ctx: *mut ProcCtx) -> u64 {
    let vars = os_env().clone();
    let mut roots = Roots::new(unsafe { &mut *ctx });
    let list = roots.push(NIL);
    let (name, value) = (roots.push(NIL), roots.push(NIL));
    for (k, v) in vars.iter().rev() {
        let t = os_text_to_list(roots.ctx, k);
        roots.set(name, t);
        let t = os_text_to_list(roots.ctx, v);
        roots.set(value, t);
        let pair = alloc_nursery(roots.ctx, 3);
        unsafe {
            *pair = (2 << 8) | KIND_TUPLE;
            *pair.add(1) = roots.get(name);
            *pair.add(2) = roots.get(value);
        }
        roots.prepend(list, pair as u64);
    }
    roots.get(list)
}

#[no_mangle]
pub extern "C" fn mana_rt_os_getpid(ctx: *mut ProcCtx) -> u64 {
    let ctx = unsafe { &mut *ctx };
    bytes_to_charlist(ctx, std::process::id().to_string().as_bytes())
}

/// `init:get_plain_arguments/0`
#[no_mangle]
pub extern "C" fn mana_rt_plain_arguments(ctx: *mut ProcCtx) -> u64 {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let mut roots = Roots::new(unsafe { &mut *ctx });
    let list = roots.push(NIL);
    for arg in args.into_iter().rev() {
        let arg = os_text_to_list(roots.ctx, &arg.into_vec());
        roots.prepend(list, arg);
    }
    roots.get(list)
}

/// `init:get_argument/1`. A native binary has only the flags that say where
/// it runs.
#[no_mangle]
pub extern "C" fn mana_rt_init_argument(ctx: *mut ProcCtx, flag: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let name = if flag & TAG_MASK == TAG_ATOM {
        atom_bytes(flag)
    } else {
        b""
    };
    let value = match name {
        b"home" => os_env().get(&b"HOME"[..]).cloned(),
        b"progname" => std::env::args_os().next().map(|program| {
            let path = std::path::PathBuf::from(program);
            path.file_name().unwrap_or_default().to_owned().into_vec()
        }),
        b"root" => Some(ROOT_DIR.to_vec()),
        _ => None,
    };
    let Some(value) = value else {
        return atom_error();
    };
    let mut roots = Roots::new(ctx);
    let text = os_text_to_list(roots.ctx, &value);
    let values = roots.push(NIL);
    roots.prepend(values, text);
    let text = roots.get(values);
    roots.set(values, NIL);
    roots.prepend(values, text);
    let values = roots.get(values);
    pair_term(roots.ctx, b"ok", values)
}

/// `code:root_dir/0`. There is no installation of Erlang.
pub(crate) const ROOT_DIR: &[u8] = b"/mana";

#[no_mangle]
pub extern "C" fn mana_rt_root_dir(ctx: *mut ProcCtx) -> u64 {
    bytes_to_charlist(unsafe { &mut *ctx }, ROOT_DIR)
}

/// Codepoints, or bytes if the text is not UTF-8.
pub(crate) fn os_text_to_list(ctx: &mut ProcCtx, text: &[u8]) -> u64 {
    match std::str::from_utf8(text) {
        Ok(_) => utf8_to_codepoint_list(ctx, text),
        Err(_) => bytes_to_charlist(ctx, text),
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_iolist_size(ctx: *mut ProcCtx, t: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let mut out = Vec::new();
    if iolist_flatten(t, &mut out).is_err() {
        return raise_badarg(ctx);
    }
    ((out.len() as i64) << 3) as u64 | TAG_SMALL
}

pub(crate) fn phash2_term(ctx: &ProcCtx, t: u64, h: &mut u64) {
    fn mix(h: &mut u64, v: u64) {
        *h = (*h ^ v).wrapping_mul(0x100000001b3);
    }
    match t & TAG_MASK {
        TAG_SMALL => mix(h, t),
        TAG_ATOM => {
            mix(h, 2);
            for &b in atom_bytes(t) {
                mix(h, b as u64);
            }
        }
        _ if t == NIL => mix(h, 3),
        TAG_CONS => {
            let mut cur = t;
            while cur & TAG_MASK == TAG_CONS {
                let p = (cur & !TAG_MASK) as *const u64;
                phash2_term(ctx, unsafe { *p }, h);
                cur = unsafe { *p.add(1) };
            }
            mix(h, 4);
            if cur != NIL {
                phash2_term(ctx, cur, h);
            }
        }
        TAG_BOXED if t != 0 => unsafe {
            let p = t as *const u64;
            let kind = *p & 0xff;
            mix(h, 5 + if kind == KIND_SUBBIN { KIND_BIN } else { kind });
            match kind {
                KIND_TUPLE | KIND_MAP => {
                    let words = payload_words(*p);
                    for i in 1..=words {
                        phash2_term(ctx, *p.add(i), h);
                    }
                }
                KIND_FLOAT => mix(h, *p.add(1)),
                KIND_BIN | KIND_SUBBIN => {
                    for &b in bin_bytes(ctx, t) {
                        mix(h, b as u64);
                    }
                }
                KIND_BIGNUM => {
                    let (neg, mag) = bignum_parts(t).unwrap();
                    mix(h, neg as u64);
                    for &l in mag {
                        mix(h, l);
                    }
                }
                _ => mix(h, *p),
            }
        },
        _ => mix(h, t),
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_phash2(ctx: *mut ProcCtx, t: u64, range: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let modulus = if range == 0 {
        1u64 << 27
    } else {
        if range & TAG_MASK != TAG_SMALL || (range as i64 >> 3) <= 0 {
            return raise_badarg(ctx);
        }
        (range as i64 >> 3) as u64
    };
    let mut h: u64 = 0xcbf29ce484222325;
    phash2_term(ctx, t, &mut h);
    (((h % modulus) as i64) << 3) as u64 | TAG_SMALL
}

const PHASH: [u32; 14] = [
    268440163, 268439161, 268435459, 268436141, 268438633, 268437017, 268438039, 268437511,
    268439627, 268440479, 268440577, 268440581, 268440593, 268440611,
];

/// The hash of an atom in the atom table of BEAM.
fn atom_hash(name: &[u8]) -> u32 {
    // Text that is latin1 has the hash of its latin1 bytes.
    let mut hash = 0u32;
    let mut bytes = name.iter().copied().peekable();
    while let Some(mut b) = bytes.next() {
        if b & 0xfe == 0xc2 {
            if let Some(next) = bytes.next_if(|n| n & 0xc0 == 0x80) {
                b = (b << 6) | (next & 0x3f);
            }
        }
        hash = (hash << 4).wrapping_add(b as u32);
        let high = hash & 0xf000_0000;
        hash ^= high >> 24;
        hash ^= high;
    }
    hash
}

/// `erlang:phash/2` is the same on every BEAM. The order of the elements of
/// `dict` and of version 1 of `sets` depends on it.
fn phash_term(ctx: &ProcCtx, t: u64, hash: &mut u32) {
    let step = |hash: &mut u32, prime: usize, v: u32| {
        *hash = hash.wrapping_mul(PHASH[prime - 1]).wrapping_add(v);
    };
    if let Some((negative, mag)) = int_mag(t) {
        let high = mag
            .last()
            .map_or(4, |&limb| if limb >> 32 == 0 { 4 } else { 8 });
        let limbs = if mag.is_empty() { vec![0] } else { mag };
        for (i, limb) in limbs.iter().enumerate() {
            let len = if i + 1 == limbs.len() { high } else { 8 };
            for b in &limb.to_le_bytes()[..len] {
                step(hash, 2, *b as u32);
            }
        }
        *hash = hash.wrapping_mul(PHASH[if negative { 3 } else { 2 }]);
        return;
    }
    if let Some(elems) = tuple_elems(t) {
        for &e in elems {
            phash_term(ctx, e, hash);
        }
        return step(hash, 9, elems.len() as u32);
    }
    if bin_parts(t).is_some() {
        let bytes = bin_bytes(ctx, t);
        for &b in bytes {
            step(hash, 1, b as u32);
        }
        return step(hash, 4, bytes.len() as u32);
    }
    if let Some((x, _)) = num_of(t) {
        let bits = if x == 0.0 { 0 } else { x.to_bits() };
        return step(hash, 6, (bits >> 32) as u32 ^ bits as u32);
    }
    match t & TAG_MASK {
        _ if t == NIL => step(hash, 3, 1),
        TAG_ATOM => step(hash, 1, atom_hash(atom_bytes(t))),
        TAG_CONS => {
            let mut cur = t;
            while cur & TAG_MASK == TAG_CONS {
                let p = (cur & !TAG_MASK) as *const u64;
                let head = unsafe { *p };
                match small_int(head).and_then(|c| u8::try_from(c).ok()) {
                    Some(b) => step(hash, 2, b as u32),
                    None => phash_term(ctx, head, hash),
                }
                cur = unsafe { *p.add(1) };
            }
            phash_term(ctx, cur, hash);
            *hash = hash.wrapping_mul(PHASH[7]);
        }
        TAG_PID => step(hash, 5, (t >> 4) as u32),
        _ => {
            let mut wide = 0;
            phash2_term(ctx, t, &mut wide);
            step(hash, 13, (wide as u32).wrapping_add(PHASH[13]));
        }
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_phash(ctx: *mut ProcCtx, t: u64, range: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some(range) = small_int(range).filter(|r| (1..=1 << 32).contains(r)) else {
        return raise_badarg(ctx);
    };
    let mut hash = 0;
    phash_term(ctx, t, &mut hash);
    ((1 + hash as u64 % range as u64) << 3) | TAG_SMALL
}

pub(crate) static UNIQUE_INTEGER: std::sync::atomic::AtomicI64 =
    std::sync::atomic::AtomicI64::new(1);

#[no_mangle]
pub extern "C" fn mana_rt_unique_integer(_ctx: *mut ProcCtx) -> u64 {
    let v = UNIQUE_INTEGER.fetch_add(1, Ordering::Relaxed);
    ((v << 3) as u64) | TAG_SMALL
}

#[no_mangle]
pub extern "C" fn mana_rt_is_record(ctx: *mut ProcCtx, t: u64, tag: u64, size: u64) -> u64 {
    if size & TAG_MASK != TAG_SMALL || tag & TAG_MASK != TAG_ATOM {
        return raise_badarg(unsafe { &mut *ctx });
    }
    if t & TAG_MASK != TAG_BOXED || t == 0 {
        return known().false_a;
    }
    let want = (size as i64 >> 3) as usize;
    unsafe {
        let p = t as *const u64;
        if *p & 0xff != KIND_TUPLE || (*p >> 8) as usize != want || want == 0 {
            return known().false_a;
        }
        if *p.add(1) == tag {
            known().true_a
        } else {
            known().false_a
        }
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_process_flag(ctx: *mut ProcCtx, flag: u64, value: u64) -> u64 {
    let ctxp = ctx;
    let ctx = unsafe { &mut *ctx };
    if flag & TAG_MASK != TAG_ATOM {
        return raise_badarg(ctx);
    }
    let size = value & TAG_MASK == TAG_SMALL && value as i64 >= 0;
    let boolean = value == known().true_a || value == known().false_a;
    let small = |v: usize| ((v as u64) << 3) | TAG_SMALL;
    let origin = &cur_proc(ctx).origin;
    match atom_bytes(flag) {
        b"trap_exit" if boolean => mana_rt_trap_exit(ctxp, value),
        b"priority" if is_one_of(value, PRIORITIES) => {
            origin.priority.swap(value, Ordering::Relaxed)
        }
        b"message_queue_data" if is_one_of(value, QUEUE_DATA) => {
            origin.message_queue_data.swap(value, Ordering::Relaxed)
        }
        // The settings below have no effect.
        b"min_heap_size" if size => small(MIN_HEAP_SIZE),
        b"min_bin_vheap_size" if size => small(MIN_BIN_VHEAP_SIZE),
        b"fullsweep_after" if size => small(FULLSWEEP_AFTER),
        b"max_heap_size" if size || type_rank(value) == 6 => max_heap_size(ctx).term(),
        b"save_calls" if size => small(0),
        b"sensitive" | b"async_dist" if boolean => known().false_a,
        b"error_handler" if value & TAG_MASK == TAG_ATOM => atom_intern(b"error_handler"),
        _ => raise_badarg(ctx),
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_system_flag(ctx: *mut ProcCtx, flag: u64, _value: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if flag & TAG_MASK != TAG_ATOM {
        return raise_badarg(ctx);
    }
    match atom_bytes(flag) {
        b"backtrace_depth"
        | b"fullsweep_after"
        | b"min_heap_size"
        | b"min_bin_vheap_size"
        | b"max_heap_size" => (8 << 3) | TAG_SMALL,
        _ => raise_badarg(ctx),
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_pt_info(ctx: *mut ProcCtx) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let count = PERSISTENT_TERMS
        .lock()
        .unwrap()
        .as_ref()
        .map(|m| m.len() as u64)
        .unwrap_or(0);
    let t = alloc_nursery(ctx, 5);
    unsafe {
        *t = (2 << 8) | KIND_MAP;
        *t.add(1) = atom_intern(b"count");
        *t.add(2) = atom_intern(b"memory");
        *t.add(3) = (count << 3) | TAG_SMALL;
        *t.add(4) = ((count * 64) << 3) | TAG_SMALL;
    }
    t as u64
}

#[no_mangle]
pub extern "C" fn mana_rt_memory(ctx: *mut ProcCtx) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let g = ctx.global;
    let old_bytes = g.old_used.load(Ordering::Relaxed) as u64 * 8;
    let nursery_bytes = g.n_scheds as u64 * ctx.nursery_words as u64 * 8;
    let processes = old_bytes + nursery_bytes;
    let atom = interned_atom_count() * 64;
    let system = atom + 1_048_576;
    let total = processes + system;
    let pairs: [(&[u8], u64); 9] = [
        (b"total", total),
        (b"processes", processes),
        (b"processes_used", processes),
        (b"system", system),
        (b"atom", atom),
        (b"atom_used", atom),
        (b"binary", 0),
        (b"code", 0),
        (b"ets", 0),
    ];
    let saved = ctx.roots_head;
    let mut fr = [0u64, 2, NIL, NIL];
    fr[0] = saved;
    ctx.roots_head = fr.as_ptr() as u64;
    for (k, v) in pairs.iter().rev() {
        let t = alloc_nursery(ctx, 3);
        unsafe {
            *t = (2 << 8) | KIND_TUPLE;
            *t.add(1) = atom_intern(k);
            *t.add(2) = (v << 3) | TAG_SMALL;
        }
        fr[3] = t as u64;
        let cell = alloc_nursery(ctx, 2);
        unsafe {
            *cell = fr[3];
            *cell.add(1) = fr[2];
        }
        fr[2] = cell as u64 | TAG_CONS;
        fr[3] = NIL;
    }
    ctx.roots_head = saved;
    fr[2]
}

#[no_mangle]
pub extern "C" fn mana_rt_statistics(ctx: *mut ProcCtx, item: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if item & TAG_MASK != TAG_ATOM {
        return raise_badarg(ctx);
    }
    match atom_bytes(item) {
        b"total_run_queue_lengths" | b"total_run_queue_lengths_all" | b"run_queue" => TAG_SMALL,
        _ => raise_badarg(ctx),
    }
}

pub(crate) fn monotonic_epoch() -> std::time::Instant {
    static EPOCH: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    *EPOCH.get_or_init(std::time::Instant::now)
}

pub(crate) fn in_time_unit(ctx: &mut ProcCtx, nanos: i128, unit: u64) -> u64 {
    let v: i128 = if unit & TAG_MASK == TAG_SMALL {
        let hz = unit as i64 >> 3;
        if hz <= 0 {
            return raise_badarg(ctx);
        }
        nanos * hz as i128 / 1_000_000_000
    } else if unit & TAG_MASK == TAG_ATOM {
        match atom_bytes(unit) {
            b"native" | b"nanosecond" | b"nano_seconds" => nanos,
            b"microsecond" | b"micro_seconds" => nanos / 1_000,
            b"millisecond" | b"milli_seconds" => nanos / 1_000_000,
            b"second" | b"seconds" => nanos / 1_000_000_000,
            b"perf_counter" => nanos,
            _ => return raise_badarg(ctx),
        }
    } else {
        return raise_badarg(ctx);
    };
    let neg = v < 0;
    let uv = v.unsigned_abs();
    let mag = bigint::normalize(vec![uv as u64, (uv >> 64) as u64]);
    make_int_mag(ctx, neg && !mag.is_empty(), &mag)
}

#[no_mangle]
pub extern "C" fn mana_rt_fun_info(ctx: *mut ProcCtx, fun: u64, item: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if fun & TAG_MASK != TAG_BOXED || fun == 0 || item & TAG_MASK != TAG_ATOM {
        return raise_badarg(ctx);
    }
    let header = unsafe { *(fun as *const u64) };
    if header & 0xff != KIND_FUN {
        return raise_badarg(ctx);
    }
    let external = header & FUN_EXTERNAL != 0;
    let capture = |i: usize| unsafe { *(fun as *const u64).add(2 + i) };
    let value = match atom_bytes(item) {
        b"arity" => (((header >> 8) & 0xff) << 3) | TAG_SMALL,
        b"env" => NIL,
        b"type" if external => atom_intern(b"external"),
        b"type" => atom_intern(b"local"),
        b"module" if external => capture(0),
        b"name" if external => capture(1),
        // Elixir's inspect needs integers here.
        b"new_index" | b"uniq" if !external => TAG_SMALL,
        b"module" | b"name" | b"index" | b"new_index" | b"uniq" | b"new_uniq" | b"pid"
        | b"refc" => known().undefined,
        _ => return raise_badarg(ctx),
    };
    let saved = ctx.roots_head;
    let mut fr = [0u64, 2, item, value];
    fr[0] = saved;
    ctx.roots_head = fr.as_ptr() as u64;
    let t = alloc_nursery(ctx, 3);
    ctx.roots_head = saved;
    unsafe {
        *t = (2 << 8) | KIND_TUPLE;
        *t.add(1) = fr[2];
        *t.add(2) = fr[3];
    }
    t as u64
}

#[no_mangle]
pub extern "C" fn mana_rt_fun_info_list(ctx: *mut ProcCtx, fun: u64) -> u64 {
    let mut roots = Roots::new(unsafe { &mut *ctx });
    let fun = roots.push(fun);
    let list = roots.push(NIL);
    if type_rank(roots.get(fun)) != 3 {
        return raise_badarg(roots.ctx);
    }
    let items: &[&[u8]] = if external_fun(roots.get(fun)).is_some() {
        &[b"module", b"name", b"arity", b"env", b"type"]
    } else {
        &[
            b"module",
            b"new_index",
            b"uniq",
            b"name",
            b"arity",
            b"env",
            b"type",
        ]
    };
    for item in items.iter().rev() {
        let pair = mana_rt_fun_info(roots.ctx, roots.get(fun), atom_intern(item));
        roots.prepend(list, pair);
    }
    roots.get(list)
}

#[no_mangle]
pub extern "C" fn mana_rt_fun_info_mfa(ctx: *mut ProcCtx, fun: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if fun & TAG_MASK != TAG_BOXED || fun == 0 {
        return raise_badarg(ctx);
    }
    let header = unsafe { *(fun as *const u64) };
    if header & 0xff != KIND_FUN {
        return raise_badarg(ctx);
    }
    let arity = (header >> 8) & 0xff;
    let (module, name) = external_fun(fun).unwrap_or((known().undefined, known().undefined));
    let t = alloc_nursery(ctx, 4);
    unsafe {
        *t = (3 << 8) | KIND_TUPLE;
        *t.add(1) = module;
        *t.add(2) = name;
        *t.add(3) = (arity << 3) | TAG_SMALL;
    }
    t as u64
}

#[no_mangle]
pub extern "C" fn mana_rt_is_process_alive(ctx: *mut ProcCtx, pid: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if pid & 0xF != PID_TAG4 {
        return raise_badarg(ctx);
    }
    if proc_ref(ctx.global, (pid >> 4) as usize).is_some() {
        known().true_a
    } else {
        known().false_a
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_monotonic_time(ctx: *mut ProcCtx, unit: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let nanos = monotonic_epoch().elapsed().as_nanos() as i128;
    in_time_unit(ctx, nanos, unit)
}

#[no_mangle]
pub extern "C" fn mana_rt_system_time(ctx: *mut ProcCtx, unit: u64) -> u64 {
    in_time_unit(unsafe { &mut *ctx }, unix_nanos(), unit)
}

#[no_mangle]
pub extern "C" fn mana_rt_convert_time_unit(ctx: *mut ProcCtx, t: u64, from: u64, to: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let v: i128 = if t & TAG_MASK == TAG_SMALL {
        (t as i64 >> 3) as i128
    } else if let Some((neg, mag)) = bignum_parts(t) {
        if mag.len() > 2 {
            return raise_badarg(ctx);
        }
        let uv = mag[0] as i128 | ((*mag.get(1).unwrap_or(&0) as i128) << 64);
        if neg {
            -uv
        } else {
            uv
        }
    } else {
        return raise_badarg(ctx);
    };
    let nanos: i128 = if from & TAG_MASK == TAG_SMALL {
        let hz = from as i64 >> 3;
        if hz <= 0 {
            return raise_badarg(ctx);
        }
        v * 1_000_000_000 / hz as i128
    } else if from & TAG_MASK != TAG_ATOM {
        return raise_badarg(ctx);
    } else {
        match atom_bytes(from) {
            b"native" | b"nanosecond" | b"nano_seconds" | b"perf_counter" => v,
            b"microsecond" | b"micro_seconds" => v * 1_000,
            b"millisecond" | b"milli_seconds" => v * 1_000_000,
            b"second" | b"seconds" => v * 1_000_000_000,
            _ => return raise_badarg(ctx),
        }
    };
    in_time_unit(ctx, nanos, to)
}

#[no_mangle]
pub extern "C" fn mana_rt_system_info(ctx: *mut ProcCtx, item: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if item & TAG_MASK != TAG_ATOM {
        return raise_badarg(ctx);
    }
    let cpus = || {
        std::thread::available_parallelism()
            .map(|n| n.get() as u64)
            .unwrap_or(1)
    };
    match atom_bytes(item) {
        b"endian" => find_atom("little").unwrap_or(NIL),
        b"otp_release" => bytes_to_charlist(ctx, b"28"),
        b"system_version" => bytes_to_charlist(ctx, b"mana\n"),
        b"version" => bytes_to_charlist(ctx, b"14.0"),
        b"emu_flavor" => atom_intern(b"emu"),
        b"os_type" => {
            let t = alloc_nursery(ctx, 3);
            unsafe {
                *t = (2 << 8) | KIND_TUPLE;
                *t.add(1) = atom_intern(b"unix");
                *t.add(2) = atom_intern(if cfg!(target_os = "macos") {
                    b"darwin"
                } else {
                    b"linux"
                });
            }
            t as u64
        }
        b"os_version" => {
            let mut name: libc::utsname = unsafe { std::mem::zeroed() };
            unsafe { libc::uname(&mut name) };
            let release = unsafe { std::ffi::CStr::from_ptr(name.release.as_ptr()) };
            let release = release.to_string_lossy();
            let mut parts = release.split(|c: char| !c.is_ascii_digit());
            let parts = [(); 3].map(|()| {
                let n: u64 = parts.next().and_then(|n| n.parse().ok()).unwrap_or(0);
                (n << 3) | TAG_SMALL
            });
            tuple_term(ctx, &parts)
        }
        b"logical_processors" | b"logical_processors_available" | b"logical_processors_online" => {
            (cpus() << 3) | TAG_SMALL
        }
        b"schedulers" | b"schedulers_online" => {
            let n = ctx.global.n_scheds as u64;
            (n << 3) | TAG_SMALL
        }
        b"process_count" => {
            let n = ctx
                .global
                .procs
                .read()
                .iter()
                .filter(|s| s.is_some())
                .count() as u64;
            (n << 3) | TAG_SMALL
        }
        b"atom_count" => (interned_atom_count() << 3) | TAG_SMALL,
        b"port_count" => ((port_count() as u64) << 3) | TAG_SMALL,
        b"process_limit" => (262_144u64 << 3) | TAG_SMALL,
        b"atom_limit" => (1_048_576u64 << 3) | TAG_SMALL,
        b"port_limit" => (65_536u64 << 3) | TAG_SMALL,
        b"os_monotonic_time_source" => {
            let cell = alloc_nursery(ctx, 5);
            unsafe {
                let t = cell.add(2);
                *t = (2 << 8) | KIND_TUPLE;
                *t.add(1) = atom_intern(b"resolution");
                *t.add(2) = ((1_000_000_000u64) << 3) | TAG_SMALL;
                *cell = t as u64;
                *cell.add(1) = NIL;
            }
            cell as u64 | TAG_CONS
        }
        _ => raise_badarg(ctx),
    }
}

/// `args` is an argument list, or the time unit of a call without arguments.
#[no_mangle]
pub extern "C" fn mana_rt_timer_tc(ctx: *mut ProcCtx, fun: u64, args: u64) -> u64 {
    let (args, unit) = if args == NIL || args & TAG_MASK == TAG_CONS {
        (args, atom_intern(b"microsecond"))
    } else {
        (NIL, args)
    };
    let t0 = monotonic_epoch().elapsed();
    let v = mana_rt_apply_fun(ctx, fun, args);
    if v == EXC_SENTINEL {
        return v;
    }
    let nanos = (monotonic_epoch().elapsed() - t0).as_nanos() as i128;
    let ctxr = unsafe { &mut *ctx };
    let time = in_time_unit(ctxr, nanos, unit);
    if time == EXC_SENTINEL {
        return time;
    }
    let saved = ctxr.roots_head;
    let mut fr = [0u64, 1, v];
    fr[0] = saved;
    ctxr.roots_head = fr.as_ptr() as u64;
    let t = alloc_nursery(ctxr, 3);
    ctxr.roots_head = saved;
    unsafe {
        *t = (2 << 8) | KIND_TUPLE;
        *t.add(1) = time;
        *t.add(2) = fr[2];
    }
    let _ = ctxr;
    t as u64
}

// TODO(timer-gc): GC integration for the timer heap.

pub(crate) struct TimerEntry {
    pub(crate) dest_pid: Option<usize>,
    pub(crate) dest_name: Option<u64>,
    pub(crate) msg: Eternal,
}

pub(crate) struct Timers {
    /// By deadline, then by reference. References increase, so timers with one
    /// deadline fire in the order of their start.
    pub(crate) entries: BTreeMap<(std::time::Instant, u64), TimerEntry>,
    pub(crate) deadlines: HashMap<u64, std::time::Instant>,
    pub(crate) notifier: Notifier,
    pub(crate) thread_started: bool,
}

pub(crate) static TIMERS: std::sync::Mutex<Option<Timers>> = std::sync::Mutex::new(None);

pub(crate) static TIMER_CV: std::sync::Condvar = std::sync::Condvar::new();

pub(crate) static TIMER_DELIVERIES: SegQueue<(usize, Eternal)> = SegQueue::new();

pub(crate) fn drain_timer_deliveries(ctx: &mut ProcCtx) {
    if TIMER_DELIVERIES.is_empty() {
        return;
    }
    // Two schedulers must not reorder the messages of one process.
    static ORDER: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _order = ORDER.lock().unwrap();
    while let Some((id, msg)) = TIMER_DELIVERIES.pop() {
        push_and_wake(ctx, id, msg.into());
    }
}

pub(crate) fn timer_thread() {
    let mut guard = TIMERS.lock().unwrap();
    loop {
        let now = std::time::Instant::now();
        let t = guard.as_mut().unwrap();
        let notifier = t.notifier;
        while let Some(first) = t.entries.first_entry() {
            if first.key().0 > now {
                break;
            }
            let ((_, ref_id), e) = first.remove_entry();
            t.deadlines.remove(&ref_id);
            let pid = e.dest_pid.or_else(|| {
                e.dest_name.and_then(|name| {
                    NAME_REGISTRY
                        .lock()
                        .unwrap()
                        .as_ref()
                        .and_then(|m| m.get(&name).copied())
                })
            });
            if let Some(pid) = pid {
                notifier.deliver(pid, e.msg);
            }
        }
        let next = t.entries.first_key_value().map(|(&(dl, _), _)| dl);
        match next {
            Some(dl) => {
                let wait = dl.saturating_duration_since(std::time::Instant::now());
                let (g2, _) = TIMER_CV.wait_timeout(guard, wait).unwrap();
                guard = g2;
            }
            None => {
                guard = TIMER_CV.wait(guard).unwrap();
            }
        }
    }
}

/// Reads a `[{Name, boolean()}]` option list of a timer BIF. `spec` holds the
/// names and their defaults. The last occurrence of a name wins.
fn timer_bool_opts<const N: usize>(opts: u64, spec: [(&[u8], bool); N]) -> Result<[bool; N], ()> {
    let mut out = spec.map(|(_, default)| default);
    let mut cur = opts;
    while cur != NIL {
        if cur & TAG_MASK != TAG_CONS {
            return Err(());
        }
        let p = (cur & !TAG_MASK) as *const u64;
        let opt = unsafe { *p };
        cur = unsafe { *p.add(1) };
        if opt & TAG_MASK != TAG_BOXED || opt == 0 {
            return Err(());
        }
        let t = opt as *const u64;
        let (k, v) = unsafe {
            if *t != (2 << 8) | KIND_TUPLE {
                return Err(());
            }
            (*t.add(1), *t.add(2))
        };
        if k & TAG_MASK != TAG_ATOM || v & TAG_MASK != TAG_ATOM {
            return Err(());
        }
        let i = spec
            .iter()
            .position(|(name, _)| *name == atom_bytes(k))
            .ok_or(())?;
        out[i] = match atom_bytes(v) {
            b"true" => true,
            b"false" => false,
            _ => return Err(()),
        };
    }
    Ok(out)
}

#[no_mangle]
pub extern "C" fn mana_rt_send_after(
    ctx: *mut ProcCtx,
    ms: u64,
    dest: u64,
    msg: u64,
    opts: u64,
    wrap: u64,
) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Ok([abs]) = timer_bool_opts(opts, [(b"abs", false)]) else {
        return raise_badarg(ctx);
    };
    // The clock of BEAM counts nanoseconds in 63 bits.
    const MAX_MS: i64 = i64::MAX / 1_000_000;
    let range = if abs { i64::MIN } else { 0 }..=MAX_MS;
    if ms & TAG_MASK != TAG_SMALL || !range.contains(&(ms as i64 >> 3)) {
        return raise_badarg(ctx);
    }
    let start = if abs {
        monotonic_epoch()
    } else {
        std::time::Instant::now()
    };
    let millis = (ms as i64 >> 3).max(0) as u64;
    let (dest_pid, dest_name) = if dest & 0xF == PID_TAG4 {
        (Some((dest >> 4) as usize), None)
    } else if dest & TAG_MASK == TAG_ATOM {
        (None, Some(dest))
    } else {
        return raise_badarg(ctx);
    };
    let r = mana_rt_make_ref(ctx as *mut ProcCtx);
    let payload = if wrap != 0 {
        let mut roots = Roots::new(ctx);
        let msg = roots.push(msg);
        let p = alloc_nursery(roots.ctx, 4);
        unsafe {
            *p = (3 << 8) | KIND_TUPLE;
            *p.add(1) = atom_intern(b"timeout");
            *p.add(2) = r;
            *p.add(3) = roots.get(msg);
        }
        eternal_deep_copy(p as u64)
    } else {
        eternal_deep_copy(msg)
    };
    let mut guard = TIMERS.lock().unwrap();
    let t = guard.get_or_insert_with(|| Timers {
        entries: BTreeMap::new(),
        deadlines: HashMap::new(),
        notifier: Notifier::new(ctx.global),
        thread_started: false,
    });
    if !t.thread_started {
        t.thread_started = true;
        std::thread::Builder::new()
            .name("mana-timers".into())
            .spawn(timer_thread)
            .expect("timer thread");
    }
    let deadline = start + std::time::Duration::from_millis(millis);
    let entry = TimerEntry {
        dest_pid,
        dest_name,
        msg: payload,
    };
    t.entries.insert((deadline, r >> 4), entry);
    t.deadlines.insert(r >> 4, deadline);
    drop(guard);
    TIMER_CV.notify_one();
    r
}

#[no_mangle]
pub extern "C" fn mana_rt_cancel_timer(ctx: *mut ProcCtx, r: u64, opts: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if r & 0xF != REF_TAG4 {
        return raise_badarg(ctx);
    }
    let Ok([is_async, info]) = timer_bool_opts(opts, [(b"async", false), (b"info", true)]) else {
        return raise_badarg(ctx);
    };
    let left = cancel_timer_entry(r >> 4);
    if !info {
        return known().ok;
    }
    if is_async {
        let msg = shared_tuple(
            ctx,
            &[atom_intern(b"cancel_timer"), r, left].map(Promoted::immediate),
        );
        push_and_wake(ctx, ctx.current, msg);
        return known().ok;
    }
    left
}

/// Removes the timer. Returns the milliseconds left, or `false` if the timer
/// is gone.
fn cancel_timer_entry(ref_id: u64) -> u64 {
    let mut guard = TIMERS.lock().unwrap();
    let Some(t) = guard.as_mut() else {
        return known().false_a;
    };
    let Some(deadline) = t.deadlines.remove(&ref_id) else {
        return known().false_a;
    };
    t.entries.remove(&(deadline, ref_id));
    let left = deadline
        .saturating_duration_since(std::time::Instant::now())
        .as_millis() as u64;
    (left << 3) | TAG_SMALL
}

/// The fields of `{{Year, Month, Day}, {Hour, Minute, Second}}`.
fn datetime_fields(t: u64) -> Option<[i64; 6]> {
    let &[date, time] = tuple_elems(t)? else {
        return None;
    };
    let (&[y, mo, d], &[h, mi, s]) = (tuple_elems(date)?, tuple_elems(time)?) else {
        return None;
    };
    let mut fields = [0; 6];
    for (field, t) in fields.iter_mut().zip([y, mo, d, h, mi, s]) {
        *field = small_int(t)?;
    }
    let [y, mo, d, h, mi, s] = fields;
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let days = match mo {
        2 => 28 + leap as i64,
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => return None,
    };
    let valid = y >= 0
        && (1..=days).contains(&d)
        && (0..24).contains(&h)
        && (0..60).contains(&mi)
        && (0..60).contains(&s);
    valid.then_some(fields)
}

fn posix_seconds([y, mo, d, h, mi, s]: [i64; 6]) -> i64 {
    let y = if mo <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let year = y.rem_euclid(400);
    let day = (153 * ((mo + 9) % 12) + 2) / 5 + d - 1;
    let days = era * 146_097 + year * 365 + year / 4 - year / 100 + day - 719_468;
    days * 86_400 + h * 3600 + mi * 60 + s
}

/// The difference between the local time and UTC at this time.
fn local_offset(secs: i64) -> i64 {
    let secs = secs as libc::time_t;
    let mut tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&secs, &mut tm) };
    tm.tm_gmtoff as i64
}

fn now_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

#[no_mangle]
pub extern "C" fn mana_rt_universaltime(ctx: *mut ProcCtx) -> u64 {
    civil_datetime(unsafe { &mut *ctx }, now_seconds())
}

#[no_mangle]
pub extern "C" fn mana_rt_localtime(ctx: *mut ProcCtx) -> u64 {
    let now = now_seconds();
    civil_datetime(unsafe { &mut *ctx }, now + local_offset(now))
}

/// The date or the time of a local `{Date, Time}`.
fn local_part(ctx: *mut ProcCtx, part: usize) -> u64 {
    tuple_elems(mana_rt_localtime(ctx)).expect("a date and a time")[part]
}

#[no_mangle]
pub extern "C" fn mana_rt_date(ctx: *mut ProcCtx) -> u64 {
    local_part(ctx, 0)
}

#[no_mangle]
pub extern "C" fn mana_rt_time(ctx: *mut ProcCtx) -> u64 {
    local_part(ctx, 1)
}

fn unix_nanos() -> i128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as i128)
}

/// `{MegaSecs, Secs, MicroSecs}`
fn timestamp_term(ctx: *mut ProcCtx, micros: i64) -> u64 {
    const M: i64 = 1_000_000;
    let parts = [micros / M / M, micros / M % M, micros % M];
    let parts = parts.map(|n| ((n as u64) << 3) | TAG_SMALL);
    tuple_term(unsafe { &mut *ctx }, &parts)
}

#[no_mangle]
pub extern "C" fn mana_rt_timestamp(ctx: *mut ProcCtx) -> u64 {
    timestamp_term(ctx, (unix_nanos() / 1_000) as i64)
}

/// `erlang:now/0`: every call returns a later time.
#[no_mangle]
pub extern "C" fn mana_rt_now(ctx: *mut ProcCtx) -> u64 {
    static LAST: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
    let now = (unix_nanos() / 1_000) as i64;
    let next = |last: i64| Some(now.max(last + 1));
    let order = Ordering::Relaxed;
    let last = LAST.fetch_update(order, order, next).unwrap_or_default();
    timestamp_term(ctx, now.max(last + 1))
}

/// The difference between the system time and the monotonic time.
#[no_mangle]
pub extern "C" fn mana_rt_time_offset(ctx: *mut ProcCtx, unit: u64) -> u64 {
    static OFFSET: std::sync::OnceLock<i128> = std::sync::OnceLock::new();
    let offset =
        *OFFSET.get_or_init(|| unix_nanos() - monotonic_epoch().elapsed().as_nanos() as i128);
    in_time_unit(unsafe { &mut *ctx }, offset, unit)
}

#[no_mangle]
pub extern "C" fn mana_rt_posixtime_to_universaltime(ctx: *mut ProcCtx, secs: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    match small_int(secs) {
        Some(secs) => civil_datetime(ctx, secs),
        None => raise_badarg(ctx),
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_universaltime_to_posixtime(ctx: *mut ProcCtx, time: u64) -> u64 {
    match datetime_fields(time) {
        Some(fields) => ((posix_seconds(fields) << 3) as u64) | TAG_SMALL,
        None => raise_badarg(unsafe { &mut *ctx }),
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_universaltime_to_localtime(ctx: *mut ProcCtx, time: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some(fields) = datetime_fields(time) else {
        return raise_badarg(ctx);
    };
    let secs = posix_seconds(fields);
    civil_datetime(ctx, secs + local_offset(secs))
}

/// `is_dst` is `true`, `false`, or `undefined`. It decides a time that occurs
/// twice.
#[no_mangle]
pub extern "C" fn mana_rt_localtime_to_universaltime(
    ctx: *mut ProcCtx,
    time: u64,
    is_dst: u64,
) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let is_dst = match is_dst {
        t if t == known().true_a => 1,
        t if t == known().false_a => 0,
        t if t == known().undefined => -1,
        _ => return raise_badarg(ctx),
    };
    let Some([y, mo, d, h, mi, s]) = datetime_fields(time) else {
        return raise_badarg(ctx);
    };
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    tm.tm_year = (y - 1900) as i32;
    tm.tm_mon = (mo - 1) as i32;
    tm.tm_mday = d as i32;
    tm.tm_hour = h as i32;
    tm.tm_min = mi as i32;
    tm.tm_sec = s as i32;
    tm.tm_isdst = is_dst;
    let secs = unsafe { libc::mktime(&mut tm) };
    civil_datetime(ctx, secs as i64)
}

/// `inet:gethostname/0`: `{ok, Name}` without the domain.
#[no_mangle]
pub extern "C" fn mana_rt_gethostname(ctx: *mut ProcCtx) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let mut name = [0u8; 256];
    unsafe { libc::gethostname(name.as_mut_ptr().cast(), name.len() - 1) };
    let host = name.split(|&b| b == 0 || b == b'.').next().unwrap_or(b"");
    let host = bytes_to_charlist(ctx, host);
    pair_term(ctx, b"ok", host)
}
