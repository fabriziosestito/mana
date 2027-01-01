//! The hash functions, HMAC, and the checksums.

use super::*;
use digest::core_api::BlockSizeUser;
use digest::{Digest, ExtendableOutput, Mac, Update};

/// The functions of one algorithm. A state is the bytes of the hasher, which
/// owns no memory, so that a term can hold it.
struct Hash {
    name: &'static str,
    /// The numeric identifier in OpenSSL.
    nid: u64,
    /// 0 for a function with an output of any length.
    size: usize,
    block_size: usize,
    init: fn() -> Vec<u8>,
    update: fn(&mut [u8], &[u8]),
    /// The state and the length of the output, which only an extendable
    /// function obeys.
    finish: fn(&[u8], usize) -> Vec<u8>,
    hmac: Option<Hmac>,
}

struct Hmac {
    init: fn(&[u8]) -> Vec<u8>,
    update: fn(&mut [u8], &[u8]),
    finish: fn(&[u8]) -> Vec<u8>,
}

fn save<T>(hasher: T) -> Vec<u8> {
    const { assert!(!std::mem::needs_drop::<T>()) };
    let mut state = vec![0u8; size_of::<T>()];
    unsafe { state.as_mut_ptr().cast::<T>().write_unaligned(hasher) };
    state
}

/// `state` must come from `save` with the same type.
fn load<T>(state: &[u8]) -> T {
    const { assert!(!std::mem::needs_drop::<T>()) };
    assert_eq!(state.len(), size_of::<T>());
    unsafe { state.as_ptr().cast::<T>().read_unaligned() }
}

fn update<T: Update>(state: &mut [u8], data: &[u8]) {
    let mut hasher: T = load(state);
    hasher.update(data);
    state.copy_from_slice(&save(hasher));
}

const fn fixed<D: Digest + Update + BlockSizeUser>(
    name: &'static str,
    nid: u64,
    size: usize,
    block_size: usize,
) -> Hash {
    type Keyed<D> = hmac::SimpleHmac<D>;
    Hash {
        name,
        nid,
        size,
        block_size,
        init: || save(D::new()),
        update: update::<D>,
        finish: |state, _| load::<D>(state).finalize().to_vec(),
        hmac: Some(Hmac {
            init: |key| {
                let mac = <Keyed<D> as Mac>::new_from_slice(key);
                save(mac.expect("HMAC takes a key of any length"))
            },
            update: update::<Keyed<D>>,
            finish: |state| load::<Keyed<D>>(state).finalize().into_bytes().to_vec(),
        }),
    }
}

const fn extendable<X: Default + Update + ExtendableOutput>(
    name: &'static str,
    nid: u64,
    block_size: usize,
) -> Hash {
    Hash {
        name,
        nid,
        size: 0,
        block_size,
        init: || save(X::default()),
        update: update::<X>,
        finish: |state, len| load::<X>(state).finalize_boxed(len).into_vec(),
        hmac: None,
    }
}

/// The algorithms of `crypto:supports(hashs)`, in its order.
static HASHES: &[Hash] = &[
    fixed::<blake2::Blake2s256>("blake2s", 1057, 32, 64),
    fixed::<blake2::Blake2b512>("blake2b", 1056, 64, 128),
    fixed::<sm3::Sm3>("sm3", 1143, 32, 64),
    extendable::<sha3::Shake256>("shake256", 1101, 136),
    extendable::<sha3::Shake128>("shake128", 1100, 168),
    fixed::<sha3::Sha3_512>("sha3_512", 1099, 64, 72),
    fixed::<sha3::Sha3_384>("sha3_384", 1098, 48, 104),
    fixed::<sha3::Sha3_256>("sha3_256", 1097, 32, 136),
    fixed::<sha3::Sha3_224>("sha3_224", 1096, 28, 144),
    fixed::<sha2::Sha512_256>("sha512_256", 1095, 32, 128),
    fixed::<sha2::Sha512_224>("sha512_224", 1094, 28, 128),
    fixed::<sha2::Sha512>("sha512", 674, 64, 128),
    fixed::<sha2::Sha384>("sha384", 673, 48, 128),
    fixed::<sha2::Sha256>("sha256", 672, 32, 64),
    fixed::<sha2::Sha224>("sha224", 675, 28, 64),
    fixed::<sha1::Sha1>("sha", 64, 20, 64),
    fixed::<ripemd::Ripemd160>("ripemd160", 117, 20, 64),
    fixed::<md5::Md5>("md5", 4, 16, 64),
    fixed::<md4::Md4>("md4", 257, 16, 64),
];

impl Hash {
    /// The length that `crypto:hash/2` returns.
    fn default_len(&self) -> usize {
        match self.name {
            "shake128" => 16,
            "shake256" => 32,
            _ => self.size,
        }
    }

    fn digest(&self, data: &[u8], len: usize) -> Vec<u8> {
        let mut state = (self.init)();
        (self.update)(&mut state, data);
        (self.finish)(&state, len)
    }
}

impl Hmac {
    fn mac(&self, key: &[u8], data: &[u8]) -> Vec<u8> {
        let mut state = (self.init)(key);
        (self.update)(&mut state, data);
        (self.finish)(&state)
    }
}

fn find_hash(alg: u64) -> Option<&'static Hash> {
    let name = (alg & TAG_MASK == TAG_ATOM).then(|| atom_bytes(alg))?;
    HASHES.iter().find(|h| h.name.as_bytes() == name)
}

/// `{Id, {File, Line}, Text}`, the errors of the C code of `crypto`.
struct CryptoError(&'static str, &'static str, u64, String);

type CryptoResult = Result<u64, CryptoError>;

fn badarg<T>(file: &'static str, line: u64, text: &str) -> Result<T, CryptoError> {
    Err(CryptoError("badarg", file, line, text.into()))
}

fn iodata(t: u64) -> Result<Vec<u8>, CryptoError> {
    let mut out = Vec::new();
    match iolist_flatten(t, &mut out) {
        Ok(()) => Ok(out),
        Err(()) => badarg("", 0, ""),
    }
}

fn run(ctx: *mut ProcCtx, f: impl FnOnce(&mut ProcCtx) -> CryptoResult) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let CryptoError(id, file, line, text) = match f(ctx) {
        Ok(t) => return t,
        Err(e) => e,
    };
    if file.is_empty() {
        return raise_badarg(ctx);
    }
    let file = shared_byte_list(ctx, file.as_bytes());
    let line = Promoted::immediate((line << 3) | TAG_SMALL);
    let place = shared_tuple(ctx, &[file, line]);
    let text = shared_byte_list(ctx, text.as_bytes());
    let id = Promoted::immediate(atom_intern(id.as_bytes()));
    ctx.exc_class = atom_error();
    ctx.exc_reason = shared_tuple(ctx, &[id, place, text]).term();
    EXC_SENTINEL
}

#[no_mangle]
pub extern "C" fn mana_rt_crypto_hash(ctx: *mut ProcCtx, alg: u64, data: u64) -> u64 {
    run(ctx, |ctx| {
        let data = iodata(data)?;
        match find_hash(alg) {
            Some(h) => Ok(bytes_to_new_bin(ctx, &h.digest(&data, h.default_len()))),
            None => badarg("hash.c", 111, "Bad digest type"),
        }
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_crypto_hash_xof(
    ctx: *mut ProcCtx,
    alg: u64,
    data: u64,
    bits: u64,
) -> u64 {
    run(ctx, |ctx| {
        let data = iodata(data)?;
        let Some(h) = find_hash(alg) else {
            return badarg("hash.c", 111, "Bad digest type");
        };
        let len = small_int(bits).and_then(|n| usize::try_from(n / 8).ok());
        let Some(len) = len.filter(|&n| h.size == 0 || n <= h.size) else {
            return badarg("hash.c", 111, "Bad output length");
        };
        let mut out = h.digest(&data, len);
        out.truncate(len);
        Ok(bytes_to_new_bin(ctx, &out))
    })
}

/// `{Tag, Algorithm, State}`
fn state_term(ctx: &mut ProcCtx, tag: &[u8], h: &Hash, state: &[u8]) -> u64 {
    let state = bytes_to_new_bin(ctx, state);
    let alg = atom_intern(h.name.as_bytes());
    tuple_term(ctx, &[atom_intern(tag), alg, state])
}

fn read_state(t: u64, tag: &[u8]) -> Option<(&'static Hash, Vec<u8>)> {
    let &[found, alg, state] = tuple_elems(t)? else {
        return None;
    };
    if found != atom_intern(tag) {
        return None;
    }
    let (p, n) = bin_parts(state)?;
    let state = unsafe { std::slice::from_raw_parts(p, n) }.to_vec();
    Some((find_hash(alg)?, state))
}

const HASH_STATE: &[u8] = b"crypto_hash";
const HMAC_STATE: &[u8] = b"crypto_hmac";

#[no_mangle]
pub extern "C" fn mana_rt_crypto_hash_init(ctx: *mut ProcCtx, alg: u64) -> u64 {
    run(ctx, |ctx| match find_hash(alg) {
        Some(h) => Ok(state_term(ctx, HASH_STATE, h, &(h.init)())),
        None => badarg("hash.c", 175, "Bad digest type"),
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_crypto_hash_update(ctx: *mut ProcCtx, state: u64, data: u64) -> u64 {
    run(ctx, |ctx| {
        let data = iodata(data)?;
        let Some((h, mut state)) = read_state(state, HASH_STATE) else {
            return badarg("hash.c", 219, "Bad state");
        };
        (h.update)(&mut state, &data);
        Ok(state_term(ctx, HASH_STATE, h, &state))
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_crypto_hash_final(ctx: *mut ProcCtx, state: u64) -> u64 {
    run(ctx, |ctx| match read_state(state, HASH_STATE) {
        Some((h, state)) => {
            let out = (h.finish)(&state, h.default_len());
            Ok(bytes_to_new_bin(ctx, &out))
        }
        None => badarg("hash.c", 253, "Bad state"),
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_crypto_hash_info(ctx: *mut ProcCtx, alg: u64) -> u64 {
    run(ctx, |ctx| {
        let Some(h) = find_hash(alg) else {
            return badarg("hash.c", 59, "Bad digest type");
        };
        let small = |n: u64| (n << 3) | TAG_SMALL;
        let info = [
            (&b"size"[..], small(h.size as u64)),
            (b"block_size", small(h.block_size as u64)),
            (b"type", small(h.nid)),
        ];
        Ok(info_map(ctx, &info))
    })
}

/// `crypto:supports/1`. A category that the runtime does not have is empty.
#[no_mangle]
pub extern "C" fn mana_rt_crypto_supports(ctx: *mut ProcCtx, category: u64) -> u64 {
    run(ctx, |ctx| {
        let names: Vec<&str> = match category {
            t if t & TAG_MASK != TAG_ATOM => return badarg("", 0, ""),
            t => match atom_bytes(t) {
                b"hashs" => HASHES.iter().map(|h| h.name).collect(),
                b"macs" => vec!["hmac"],
                b"ciphers" | b"kems" | b"public_keys" | b"curves" | b"rsa_opts" => vec![],
                _ => return badarg("", 0, ""),
            },
        };
        let mut roots = Roots::new(ctx);
        let list = roots.push(NIL);
        for name in names.iter().rev() {
            roots.prepend(list, atom_intern(name.as_bytes()));
        }
        Ok(roots.get(list))
    })
}

fn find_hmac(kind: u64, alg: u64) -> Result<(&'static Hash, &'static Hmac), CryptoError> {
    let name = (kind & TAG_MASK == TAG_ATOM).then(|| atom_bytes(kind));
    match name {
        Some(b"hmac") => {}
        Some(name @ (b"cmac" | b"poly1305")) => {
            let text = format!("Unsupported algorithm: {}", String::from_utf8_lossy(name));
            return Err(CryptoError("notsup", "mac.c", 251, text));
        }
        _ => return badarg("mac.c", 251, "Unknown mac algorithm"),
    }
    let Some(h) = find_hash(alg) else {
        return badarg("mac.c", 281, "Bad digest algorithm for HMAC");
    };
    match &h.hmac {
        Some(hmac) => Ok((h, hmac)),
        None => {
            let text = "Couldn't get mac".into();
            Err(CryptoError("error", "mac.c", 405, text))
        }
    }
}

/// The first `len` bytes, or all if `len` is 0.
fn truncated(ctx: &mut ProcCtx, mac: &[u8], len: u64) -> CryptoResult {
    if len == 0 {
        return Ok(bytes_to_new_bin(ctx, mac));
    }
    let len = small_int(len).and_then(|n| usize::try_from(n).ok());
    match len.filter(|&n| n >= 1).and_then(|n| mac.get(..n)) {
        Some(mac) => Ok(bytes_to_new_bin(ctx, mac)),
        None => badarg("", 0, ""),
    }
}

/// `crypto:mac/4`, and `crypto:macN/5` if `len` is not 0.
#[no_mangle]
pub extern "C" fn mana_rt_crypto_mac(
    ctx: *mut ProcCtx,
    kind: u64,
    alg: u64,
    key: u64,
    data: u64,
    len: u64,
) -> u64 {
    run(ctx, |ctx| {
        let (key, data) = (iodata(key)?, iodata(data)?);
        let (_, hmac) = find_hmac(kind, alg)?;
        truncated(ctx, &hmac.mac(&key, &data), len)
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_crypto_mac_init(ctx: *mut ProcCtx, kind: u64, alg: u64, key: u64) -> u64 {
    run(ctx, |ctx| {
        let key = iodata(key)?;
        let (h, hmac) = find_hmac(kind, alg)?;
        Ok(state_term(ctx, HMAC_STATE, h, &(hmac.init)(&key)))
    })
}

fn read_hmac_state(t: u64) -> Result<(&'static Hash, &'static Hmac, Vec<u8>), CryptoError> {
    let state = read_state(t, HMAC_STATE);
    match state.and_then(|(h, state)| Some((h, h.hmac.as_ref()?, state))) {
        Some(state) => Ok(state),
        None => badarg("mac.c", 700, "Bad ref"),
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_crypto_mac_update(ctx: *mut ProcCtx, state: u64, data: u64) -> u64 {
    run(ctx, |ctx| {
        let data = iodata(data)?;
        let (h, hmac, mut state) = read_hmac_state(state)?;
        (hmac.update)(&mut state, &data);
        Ok(state_term(ctx, HMAC_STATE, h, &state))
    })
}

/// `crypto:mac_final/1`, and `crypto:mac_finalN/2` if `len` is not 0.
#[no_mangle]
pub extern "C" fn mana_rt_crypto_mac_final(ctx: *mut ProcCtx, state: u64, len: u64) -> u64 {
    run(ctx, |ctx| {
        let (_, hmac, state) = read_hmac_state(state)?;
        truncated(ctx, &(hmac.finish)(&state), len)
    })
}

fn pbkdf2(hmac: &Hmac, pass: &[u8], salt: &[u8], iters: u64, len: usize) -> Vec<u8> {
    let keyed = (hmac.init)(pass);
    let mac = |data: &[u8]| {
        let mut state = keyed.clone();
        (hmac.update)(&mut state, data);
        (hmac.finish)(&state)
    };
    let mut out = Vec::with_capacity(len);
    for i in 1u32.. {
        if out.len() >= len {
            break;
        }
        let mut u = mac(&[salt, &i.to_be_bytes()].concat());
        let mut t = u.clone();
        for _ in 1..iters {
            u = mac(&u);
            for (ti, ui) in t.iter_mut().zip(u.iter()) {
                *ti ^= ui;
            }
        }
        out.extend_from_slice(&t);
    }
    out.truncate(len);
    out
}

#[no_mangle]
pub extern "C" fn mana_rt_crypto_pbkdf2(
    ctx: *mut ProcCtx,
    alg: u64,
    pass: u64,
    salt: u64,
    iters: u64,
    len: u64,
) -> u64 {
    run(ctx, |ctx| {
        let (pass, salt) = (iodata(pass)?, iodata(salt)?);
        let Some(h) = find_hash(alg) else {
            return badarg("pbkdf2_hmac.c", 36, "Bad digest type");
        };
        let old = matches!(h.name, "sha" | "sha224" | "sha256" | "sha384" | "sha512");
        let Some(hmac) = h.hmac.as_ref().filter(|_| old) else {
            return badarg("pbkdf2_hmac.c", 40, "Not eligible digest type");
        };
        let positive = |t| small_int(t).filter(|&n| n > 0).map(|n| n as u64);
        let (Some(iters), Some(len)) = (positive(iters), positive(len)) else {
            return badarg("", 0, "");
        };
        let key = pbkdf2(hmac, &pass, &salt, iters, len as usize);
        Ok(bytes_to_new_bin(ctx, &key))
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_crypto_rand(ctx: *mut ProcCtx, len: u64) -> u64 {
    run(ctx, |ctx| {
        let Some(len) = small_int(len).filter(|&n| n >= 0) else {
            return badarg("", 0, "");
        };
        let mut buf = vec![0u8; len as usize];
        if getrandom::getrandom(&mut buf).is_err() {
            return badarg("", 0, "");
        }
        Ok(bytes_to_new_bin(ctx, &buf))
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_crypto_exor(ctx: *mut ProcCtx, a: u64, b: u64) -> u64 {
    run(ctx, |ctx| {
        let (a, b) = (iodata(a)?, iodata(b)?);
        if a.len() != b.len() {
            return badarg("", 0, "");
        }
        let out: Vec<u8> = a.iter().zip(&b).map(|(x, y)| x ^ y).collect();
        Ok(bytes_to_new_bin(ctx, &out))
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_crypto_hash_equals(ctx: *mut ProcCtx, a: u64, b: u64) -> u64 {
    run(ctx, |ctx| {
        let same_len = matches!((bin_parts(a), bin_parts(b)), (Some(a), Some(b)) if a.1 == b.1);
        if !same_len {
            return badarg("", 0, "");
        }
        let (a, b) = (bin_bytes(ctx, a), bin_bytes(ctx, b));
        let diff = a.iter().zip(b).fold(0, |acc, (x, y)| acc | (x ^ y));
        let k = known();
        Ok(if diff == 0 { k.true_a } else { k.false_a })
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_md5(ctx: *mut ProcCtx, data: u64) -> u64 {
    run(ctx, |ctx| {
        let digest = md5::Md5::digest(iodata(data)?);
        Ok(bytes_to_new_bin(ctx, &digest))
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_md5_init(ctx: *mut ProcCtx) -> u64 {
    bytes_to_new_bin(unsafe { &mut *ctx }, &save(md5::Md5::new()))
}

fn md5_state(ctx: &ProcCtx, t: u64) -> Result<Vec<u8>, CryptoError> {
    let state = bin_bytes(ctx, t);
    if state.len() != size_of::<md5::Md5>() {
        return badarg("", 0, "");
    }
    Ok(state.to_vec())
}

#[no_mangle]
pub extern "C" fn mana_rt_md5_update(ctx: *mut ProcCtx, state: u64, data: u64) -> u64 {
    run(ctx, |ctx| {
        let mut state = md5_state(ctx, state)?;
        update::<md5::Md5>(&mut state, &iodata(data)?);
        Ok(bytes_to_new_bin(ctx, &state))
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_md5_final(ctx: *mut ProcCtx, state: u64) -> u64 {
    run(ctx, |ctx| {
        let state = md5_state(ctx, state)?;
        Ok(bytes_to_new_bin(ctx, &load::<md5::Md5>(&state).finalize()))
    })
}

/// A checksum that an Erlang function takes or returns.
fn checksum(t: u64) -> Result<u32, CryptoError> {
    match small_int(t).and_then(|n| u32::try_from(n).ok()) {
        Some(n) => Ok(n),
        None => badarg("", 0, ""),
    }
}

fn length(t: u64) -> Result<u64, CryptoError> {
    match small_int(t).and_then(|n| u64::try_from(n).ok()) {
        Some(n) => Ok(n),
        None => badarg("", 0, ""),
    }
}

/// `old` is the checksum of the data before `data`.
#[no_mangle]
pub extern "C" fn mana_rt_crc32(ctx: *mut ProcCtx, old: u64, data: u64) -> u64 {
    run(ctx, |_| {
        let mut hasher = crc32fast::Hasher::new_with_initial(checksum(old)?);
        hasher.update(&iodata(data)?);
        Ok(((hasher.finalize() as u64) << 3) | TAG_SMALL)
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_crc32_combine(ctx: *mut ProcCtx, a: u64, b: u64, len: u64) -> u64 {
    run(ctx, |_| {
        let mut hasher = crc32fast::Hasher::new_with_initial(checksum(a)?);
        hasher.combine(&crc32fast::Hasher::new_with_initial_len(
            checksum(b)?,
            length(len)?,
        ));
        Ok(((hasher.finalize() as u64) << 3) | TAG_SMALL)
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_adler32(ctx: *mut ProcCtx, old: u64, data: u64) -> u64 {
    run(ctx, |_| {
        let mut adler = adler2::Adler32::from_checksum(checksum(old)?);
        adler.write_slice(&iodata(data)?);
        Ok(((adler.checksum() as u64) << 3) | TAG_SMALL)
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_adler32_combine(ctx: *mut ProcCtx, a: u64, b: u64, len: u64) -> u64 {
    const BASE: u64 = 65_521;
    run(ctx, |_| {
        let (a, b) = (checksum(a)? as u64, checksum(b)? as u64);
        let len = length(len)? % BASE;
        let (a1, a2) = (a & 0xffff, a >> 16);
        let (b1, b2) = (b & 0xffff, b >> 16);
        let low = (a1 + b1 + BASE - 1) % BASE;
        let high = (a2 + b2 + len * (a1 + BASE - 1)) % BASE;
        Ok((((high << 16) | low) << 3) | TAG_SMALL)
    })
}

#[cfg(test)]
mod tests {
    use super::HASHES;

    /// The vectors of RFC 1320.
    #[test]
    fn md4() {
        let md4 = HASHES.iter().find(|h| h.name == "md4").unwrap();
        for (data, hex) in [
            ("", "31d6cfe0d16ae931b73c59d7e0c089c0"),
            ("abc", "a448017aaf21d8525fc10ae87aa6729d"),
        ] {
            let digest = md4.digest(data.as_bytes(), md4.size);
            let text: String = digest.iter().map(|b| format!("{b:02x}")).collect();
            assert_eq!(text, hex);
        }
    }
}
