//! `erlang:fun_info`: the origin of a fun.

use super::decode_packet::small_of;
use super::*;

/// The record that codegen writes for a fun of the source, see `fun_origin.rs` there.
#[repr(C)]
struct FunOrigin {
    code: usize,
    /// The atom without its tag.
    module: u64,
    name: *const u8,
    name_len: usize,
    env: usize,
    index: i64,
    md5: *const [u8; 16],
}

extern "C" {
    #[cfg_attr(target_os = "macos", link_name = "\u{1}section$start$__DATA$mana_funs")]
    static __start_mana_funs: u64;
    #[cfg_attr(target_os = "macos", link_name = "\u{1}section$end$__DATA$mana_funs")]
    static __stop_mana_funs: u64;
}

/// The records of the linker section, which codegen never writes to.
struct Origins(rustc_hash::FxHashMap<usize, &'static FunOrigin>);
unsafe impl Send for Origins {}
unsafe impl Sync for Origins {}

static ORIGINS: std::sync::LazyLock<Origins> = std::sync::LazyLock::new(|| {
    let start = (&raw const __start_mana_funs).cast::<FunOrigin>();
    let bytes = &raw const __stop_mana_funs as usize - start as usize;
    let records: &'static [FunOrigin] =
        unsafe { std::slice::from_raw_parts(start, bytes / size_of::<FunOrigin>()) };
    let funs = records.iter().filter(|origin| origin.code != 0);
    Origins(funs.map(|origin| (origin.code, origin)).collect())
});

impl FunOrigin {
    fn of(fun: u64) -> Option<&'static FunOrigin> {
        let code = unsafe { *(fun as *const u64).add(1) } as usize;
        ORIGINS.0.get(&code).copied()
    }

    /// `None` for a fun that no beam file names, such as a named fun of Erlang.
    fn name(&self) -> Option<u64> {
        let name = unsafe { std::slice::from_raw_parts(self.name, self.name_len) };
        (!name.is_empty()).then(|| atom_intern(name))
    }

    fn index(&self) -> Option<u64> {
        (self.index >= 0).then(|| small_of(self.index))
    }

    fn md5(&self) -> Option<&'static [u8; 16]> {
        unsafe { self.md5.as_ref() }
    }

    /// The first 27 bits of the digest.
    fn uniq(&self) -> Option<u64> {
        let first = self.md5()?.first_chunk()?;
        Some(small_of((u32::from_be_bytes(*first) >> 5) as i64))
    }
}

/// `Module.Index.Uniq`, the text of a local fun.
pub(crate) fn local_fun_text(fun: u64) -> Option<Vec<u8>> {
    let origin = FunOrigin::of(fun)?;
    let (index, uniq) = (small_int(origin.index()?)?, small_int(origin.uniq()?)?);
    let mut text = atom_bytes(origin.module | TAG_ATOM).to_vec();
    text.extend_from_slice(format!(".{index}.{uniq}").as_bytes());
    Some(text)
}

fn local_env(ctx: &mut ProcCtx, fun: u64, origin: Option<&FunOrigin>) -> u64 {
    let mut roots = Roots::new(ctx);
    let fun = roots.push(fun);
    let list = roots.push(NIL);
    for i in (0..origin.map_or(0, |origin| origin.env)).rev() {
        let capture = unsafe { *(roots.get(fun) as *const u64).add(2 + i) };
        roots.prepend(list, capture);
    }
    roots.get(list)
}

/// The value of `item`, or `None` for an item that does not exist.
fn fun_item(ctx: &mut ProcCtx, fun: u64, item: &[u8]) -> Option<u64> {
    let arity = small_of(fun_arity(fun)? as i64);
    let undefined = known().undefined;
    if let Some((module, name)) = external_fun(fun) {
        return Some(match item {
            b"arity" => arity,
            b"env" => NIL,
            b"type" => atom_intern(b"external"),
            b"module" => module,
            b"name" => name,
            b"index" | b"new_index" | b"uniq" | b"new_uniq" | b"pid" | b"refc" => undefined,
            _ => return None,
        });
    }
    let origin = FunOrigin::of(fun);
    Some(match item {
        b"arity" => arity,
        b"env" => local_env(ctx, fun, origin),
        b"type" => atom_intern(b"local"),
        b"module" => origin.map_or(undefined, |origin| origin.module | TAG_ATOM),
        b"name" => origin.and_then(FunOrigin::name).unwrap_or(undefined),
        b"index" => origin.and_then(FunOrigin::index).unwrap_or(undefined),
        // Elixir's inspect needs integers here.
        b"new_index" => origin.and_then(FunOrigin::index).unwrap_or(TAG_SMALL),
        b"uniq" => origin.and_then(FunOrigin::uniq).unwrap_or(TAG_SMALL),
        b"new_uniq" => match origin.and_then(FunOrigin::md5) {
            Some(md5) => bytes_to_new_bin(ctx, md5),
            None => undefined,
        },
        // The values of BEAM for a fun of a module that it does not replace.
        b"pid" => make_pid(0),
        b"refc" => small_of(1),
        _ => return None,
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_fun_info(ctx: *mut ProcCtx, fun: u64, item: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if item & TAG_MASK != TAG_ATOM {
        return raise_badarg(ctx);
    }
    match fun_item(ctx, fun, atom_bytes(item)) {
        Some(value) => tuple_term(ctx, &[item, value]),
        None => raise_badarg(ctx),
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_fun_info_list(ctx: *mut ProcCtx, fun: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if fun_arity(fun).is_none() {
        return raise_badarg(ctx);
    }
    let mut roots = Roots::new(ctx);
    let fun = roots.push(fun);
    let list = roots.push(NIL);
    let items: &[&[u8]] = if external_fun(roots.get(fun)).is_some() {
        &[b"module", b"name", b"arity", b"env", b"type"]
    } else {
        &[
            b"pid",
            b"module",
            b"new_index",
            b"new_uniq",
            b"index",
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
    if fun_arity(fun).is_none() {
        return raise_badarg(ctx);
    }
    // Immediate terms. None needs a root.
    let items: [&[u8]; 3] = [b"module", b"name", b"arity"];
    let mfa = items.map(|item| fun_item(ctx, fun, item).expect("an item of a fun"));
    tuple_term(ctx, &mfa)
}
