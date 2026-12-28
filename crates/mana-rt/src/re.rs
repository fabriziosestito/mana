//! Known divergences from the BEAM: the crate does not support
//! backreferences or lookaround.

use super::*;

pub(crate) struct ReTable {
    pub(crate) by_key: std::collections::HashMap<(ReFlags, String), usize>,
    // Arc, not Regex: a `Regex` clone gets a fresh lazy-DFA cache pool.
    pub(crate) regexes: Vec<std::sync::Arc<regex::Regex>>,
}

pub(crate) static RE_TABLE: std::sync::Mutex<Option<ReTable>> = std::sync::Mutex::new(None);

#[derive(Default, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct ReFlags {
    pub(crate) caseless: bool,
    pub(crate) multiline: bool,
    pub(crate) dotall: bool,
    pub(crate) extended: bool,
    pub(crate) ungreedy: bool,
    /// `{newline, anycrlf}`: `^`, `$` and `.` treat \r, \n and \r\n as line ends.
    pub(crate) crlf: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CaptureType {
    Index,
    Binary,
    List,
}

pub(crate) struct ReRunOpts {
    pub(crate) global: bool,
    pub(crate) anchored: bool,
    pub(crate) offset: usize,
    /// A list of group ids, one of the `capture` atoms, or 0 for `all`.
    pub(crate) capture_spec: u64,
    pub(crate) capture_type: CaptureType,
}

/// Which function the options belong to. The sets of valid options differ.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReCall {
    Compile,
    Run,
    Import,
}

pub(crate) enum ReOptError {
    Invalid,
    /// Valid on BEAM, but the `regex` crate has no equivalent.
    Unsupported(u64),
}

fn raise_re_opt(ctx: &mut ProcCtx, e: ReOptError) -> u64 {
    match e {
        ReOptError::Invalid => raise_badarg(ctx),
        ReOptError::Unsupported(opt) => raise_pair(ctx, atom_intern(b"unsupported_re_option"), opt),
    }
}

pub(crate) fn term_to_source(ctx: &ProcCtx, t: u64) -> Option<Vec<u8>> {
    if bin_parts(t).is_some() {
        return Some(bin_bytes(ctx, t).to_vec());
    }
    let mut out = Vec::new();
    let mut cur = t;
    loop {
        if cur == NIL {
            return Some(out);
        }
        if cur & TAG_MASK != TAG_CONS {
            return None;
        }
        let p = (cur & !TAG_MASK) as *const u64;
        let h = unsafe { *p };
        if h & TAG_MASK != TAG_SMALL {
            return None;
        }
        let cp = h as i64 >> 3;
        let c = u32::try_from(cp).ok().and_then(char::from_u32)?;
        let mut buf = [0u8; 4];
        out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
        cur = unsafe { *p.add(1) };
    }
}

pub(crate) fn re_intern(source: &str, fl: ReFlags) -> Result<usize, String> {
    let key = (fl, source.to_string());
    let mut guard = RE_TABLE.lock().unwrap();
    let tab = guard.get_or_insert_with(|| ReTable {
        by_key: Default::default(),
        regexes: Vec::new(),
    });
    if let Some(&i) = tab.by_key.get(&key) {
        return Ok(i);
    }
    let re = regex::RegexBuilder::new(source)
        .case_insensitive(fl.caseless)
        .multi_line(fl.multiline)
        .dot_matches_new_line(fl.dotall)
        .ignore_whitespace(fl.extended)
        .swap_greed(fl.ungreedy)
        .crlf(fl.crlf)
        .build()
        .map_err(|e| e.to_string())?;
    tab.regexes.push(std::sync::Arc::new(re));
    let idx = tab.regexes.len() - 1;
    tab.by_key.insert(key, idx);
    Ok(idx)
}

pub(crate) fn parse_re_opts(opts: u64, call: ReCall) -> Result<(ReFlags, ReRunOpts), ReOptError> {
    use ReOptError::{Invalid, Unsupported};
    let mut fl = ReFlags::default();
    let mut run = ReRunOpts {
        global: false,
        anchored: false,
        offset: 0,
        capture_spec: 0,
        capture_type: CaptureType::Index,
    };
    let is_run = call == ReCall::Run;
    let mut cur = opts;
    while cur != NIL {
        if cur & TAG_MASK != TAG_CONS {
            return Err(Invalid);
        }
        let p = (cur & !TAG_MASK) as *const u64;
        let opt = unsafe { *p };
        cur = unsafe { *p.add(1) };
        if opt & TAG_MASK == TAG_ATOM {
            match atom_bytes(opt) {
                b"caseless" => fl.caseless = true,
                b"multiline" => fl.multiline = true,
                b"dotall" => fl.dotall = true,
                b"extended" => fl.extended = true,
                b"ungreedy" => fl.ungreedy = true,
                b"anchored" if is_run => run.anchored = true,
                // The crate is always in Unicode mode, runs in linear time, and
                // has no \R, so these change nothing.
                b"unicode" | b"ucp" | b"never_utf" | b"no_start_optimize" | b"dollar_endonly"
                | b"bsr_anycrlf" | b"bsr_unicode" => {}
                b"global" if is_run => run.global = true,
                b"report_errors" if is_run => {}
                b"export" if call == ReCall::Import => {}
                b"export" if call == ReCall::Compile => return Err(Unsupported(opt)),
                b"notbol" | b"noteol" | b"notempty" | b"notempty_atstart" if is_run => {
                    return Err(Unsupported(opt))
                }
                b"anchored" | b"firstline" | b"no_auto_capture" | b"dupnames" => {
                    return Err(Unsupported(opt))
                }
                _ => return Err(Invalid),
            }
            continue;
        }
        let elems = tuple_elems(opt).ok_or(Invalid)?;
        let tag = match elems.first() {
            Some(&t) if t & TAG_MASK == TAG_ATOM => atom_bytes(t),
            _ => return Err(Invalid),
        };
        match (tag, &elems[1..]) {
            (b"capture", &[spec]) if is_run => {
                run.capture_spec = check_capture_spec(spec)?;
                run.capture_type = CaptureType::Index;
            }
            (b"capture", &[spec, ty]) if is_run && ty & TAG_MASK == TAG_ATOM => {
                run.capture_spec = check_capture_spec(spec)?;
                run.capture_type = match atom_bytes(ty) {
                    b"index" => CaptureType::Index,
                    b"binary" => CaptureType::Binary,
                    b"list" => CaptureType::List,
                    _ => return Err(Invalid),
                };
            }
            (b"offset", &[n]) if is_run && n & TAG_MASK == TAG_SMALL => {
                run.offset = usize::try_from(n as i64 >> 3).map_err(|_| Invalid)?;
            }
            (b"match_limit" | b"match_limit_recursion", &[n])
                if is_run && n & TAG_MASK == TAG_SMALL => {}
            (b"newline", &[nl]) if nl & TAG_MASK == TAG_ATOM => match atom_bytes(nl) {
                b"lf" => fl.crlf = false,
                b"anycrlf" => fl.crlf = true,
                b"cr" | b"crlf" | b"any" | b"nul" => return Err(Unsupported(opt)),
                _ => return Err(Invalid),
            },
            _ => return Err(Invalid),
        }
    }
    Ok((fl, run))
}

fn check_capture_spec(spec: u64) -> Result<u64, ReOptError> {
    let valid = if spec & TAG_MASK == TAG_ATOM {
        matches!(
            atom_bytes(spec),
            b"all" | b"all_but_first" | b"all_names" | b"first" | b"none"
        )
    } else {
        spec & TAG_MASK == TAG_CONS || spec == NIL
    };
    if valid {
        Ok(spec)
    } else {
        Err(ReOptError::Invalid)
    }
}

pub(crate) fn re_resolve(ctx: &ProcCtx, pat: u64, fl: ReFlags) -> Result<usize, String> {
    if pat & TAG_MASK == TAG_BOXED && pat != 0 {
        let hp = pat as *const u64;
        let h = unsafe { *hp };
        if h & 0xff == KIND_TUPLE && h >> 8 == 2 {
            let tag = unsafe { *hp.add(1) };
            if tag & TAG_MASK == TAG_ATOM && atom_bytes(tag) == b"mana_re" {
                let idx = unsafe { *hp.add(2) };
                return Ok((idx as i64 >> 3) as usize);
            }
        }
    }
    let src = term_to_source(ctx, pat).ok_or_else(|| "bad pattern".to_string())?;
    let s = String::from_utf8(src).map_err(|e| e.to_string())?;
    re_intern(&s, fl)
}

pub(crate) fn cap_term(
    ctx: &mut ProcCtx,
    hay: &[u8],
    g: Option<(usize, usize)>,
    ty: CaptureType,
) -> u64 {
    match ty {
        CaptureType::Index => {
            let (s, l) = match g {
                Some((a, b)) => (a as i64, (b - a) as i64),
                None => (-1, 0),
            };
            let t = alloc_nursery(ctx, 3);
            unsafe {
                *t = (2 << 8) | KIND_TUPLE;
                *t.add(1) = ((s << 3) as u64) | TAG_SMALL;
                *t.add(2) = ((l << 3) as u64) | TAG_SMALL;
            }
            t as u64
        }
        CaptureType::Binary => match g {
            Some((a, b)) => bytes_to_new_bin(ctx, &hay[a..b]),
            None => bytes_to_new_bin(ctx, b""),
        },
        CaptureType::List => match g {
            Some((a, b)) => utf8_to_codepoint_list(ctx, &hay[a..b]),
            None => NIL,
        },
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_re_run(ctx: *mut ProcCtx, subject: u64, pat: u64, opts: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some(hay) = term_to_source(ctx, subject) else {
        return raise_badarg(ctx);
    };
    let (fl, run) = match parse_re_opts(opts, ReCall::Run) {
        Ok(o) => o,
        Err(e) => return raise_re_opt(ctx, e),
    };
    let idx = match re_resolve(ctx, pat, fl) {
        Ok(i) => i,
        Err(_) => return raise_badarg(ctx),
    };
    let re = {
        let guard = RE_TABLE.lock().unwrap();
        guard.as_ref().unwrap().regexes[idx].clone()
    };
    let hay_str = match std::str::from_utf8(&hay) {
        Ok(s) => s,
        Err(_) => return raise_badarg(ctx),
    };
    let mut all: Vec<Vec<Option<(usize, usize)>>> = Vec::new();
    let mut pos = run.offset;
    if !hay_str.is_char_boundary(pos) {
        return raise_badarg(ctx);
    }
    loop {
        let Some(caps) = re.captures_at(hay_str, pos) else {
            break;
        };
        let whole = caps.get(0).unwrap();
        // The search is leftmost, so a match at `pos` is the first one found.
        if run.anchored && whole.start() != pos {
            break;
        }
        let groups: Vec<Option<(usize, usize)>> = (0..caps.len())
            .map(|i| caps.get(i).map(|m| (m.start(), m.end())))
            .collect();
        all.push(groups);
        if !run.global {
            break;
        }
        pos = if whole.end() > whole.start() {
            whole.end()
        } else {
            match hay_str[whole.end()..].chars().next() {
                Some(c) => whole.end() + c.len_utf8(),
                None => break,
            }
        };
    }
    if all.is_empty() {
        return find_atom("nomatch").expect("nomatch atom");
    }
    if run.capture_spec & TAG_MASK == TAG_ATOM && atom_bytes(run.capture_spec) == b"none" {
        return find_atom("match").expect("match atom");
    }
    let names: Vec<Option<String>> = re
        .capture_names()
        .map(|n| n.map(|s| s.to_string()))
        .collect();
    // Resolved before the first allocation, because the spec is not rooted.
    // `None` captures every group.
    let wanted: Option<Vec<Option<usize>>> = {
        let spec = run.capture_spec;
        if spec & TAG_MASK == TAG_ATOM {
            match atom_bytes(spec) {
                b"first" => Some(vec![Some(0)]),
                b"all_but_first" => Some((1..names.len()).map(Some).collect()),
                b"all_names" => {
                    let mut named: Vec<usize> =
                        (0..names.len()).filter(|&i| names[i].is_some()).collect();
                    named.sort_by(|&a, &b| names[a].cmp(&names[b]));
                    Some(named.into_iter().map(Some).collect())
                }
                _ => None,
            }
        } else if spec == 0 {
            None
        } else {
            let mut out = Vec::new();
            let mut cur = spec;
            while cur != NIL && cur & TAG_MASK == TAG_CONS {
                let p = (cur & !TAG_MASK) as *const u64;
                let item = unsafe { *p };
                let g = if item & TAG_MASK == TAG_SMALL {
                    usize::try_from(item as i64 >> 3).ok()
                } else {
                    let want: Vec<u8> = if item & TAG_MASK == TAG_ATOM {
                        atom_bytes(item).to_vec()
                    } else {
                        bin_bytes(ctx, item).to_vec()
                    };
                    names
                        .iter()
                        .position(|n| n.as_deref().map(|s| s.as_bytes()) == Some(&want[..]))
                };
                out.push(g);
                cur = unsafe { *p.add(1) };
            }
            Some(out)
        }
    };
    let select = |groups: &Vec<Option<(usize, usize)>>| match &wanted {
        None => groups.clone(),
        Some(ids) => ids
            .iter()
            .map(|id| id.and_then(|i| groups.get(i).copied().flatten()))
            .collect(),
    };
    let build_caps = |ctx: &mut ProcCtx, groups: &Vec<Option<(usize, usize)>>| -> u64 {
        let sel = select(groups);
        let saved = ctx.roots_head;
        let mut fr = [0u64, 2, NIL, 0];
        fr[0] = saved;
        ctx.roots_head = fr.as_ptr() as u64;
        for g in sel.iter().rev() {
            fr[3] = cap_term(ctx, &hay, *g, run.capture_type);
            let cell = alloc_nursery(ctx, 2);
            unsafe {
                *cell = fr[3];
                *cell.add(1) = fr[2];
            }
            fr[2] = cell as u64 | TAG_CONS;
            fr[3] = 0;
        }
        ctx.roots_head = saved;
        fr[2]
    };
    let payload = if run.global {
        let saved = ctx.roots_head;
        let mut fr = [0u64, 2, NIL, 0];
        fr[0] = saved;
        ctx.roots_head = fr.as_ptr() as u64;
        for groups in all.iter().rev() {
            fr[3] = build_caps(ctx, groups);
            let cell = alloc_nursery(ctx, 2);
            unsafe {
                *cell = fr[3];
                *cell.add(1) = fr[2];
            }
            fr[2] = cell as u64 | TAG_CONS;
            fr[3] = 0;
        }
        ctx.roots_head = saved;
        fr[2]
    } else {
        build_caps(ctx, &all[0])
    };
    let saved = ctx.roots_head;
    let mut fr = [0u64, 1, payload];
    fr[0] = saved;
    ctx.roots_head = fr.as_ptr() as u64;
    let t = alloc_nursery(ctx, 3);
    ctx.roots_head = saved;
    unsafe {
        *t = (2 << 8) | KIND_TUPLE;
        *t.add(1) = find_atom("match").expect("match atom");
        *t.add(2) = fr[2];
    }
    t as u64
}

/// re:import/1. The PCRE2 bytecode in the exported pattern means nothing to
/// the `regex` crate, so this compiles the source that the tuple carries.
#[no_mangle]
pub extern "C" fn mana_rt_re_import(ctx: *mut ProcCtx, exported: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if exported & TAG_MASK != TAG_BOXED || exported == 0 {
        return raise_badarg(ctx);
    }
    let t = exported as *const u64;
    let (tag, source, opts) = unsafe {
        if *t != (5 << 8) | KIND_TUPLE {
            return raise_badarg(ctx);
        }
        (*t.add(1), *t.add(3), *t.add(4))
    };
    if tag & TAG_MASK != TAG_ATOM || atom_bytes(tag) != b"re_exported_pattern" {
        return raise_badarg(ctx);
    }
    let (fl, _) = match parse_re_opts(opts, ReCall::Import) {
        Ok(o) => o,
        Err(e) => return raise_re_opt(ctx, e),
    };
    let Ok(idx) = re_resolve(ctx, source, fl) else {
        return raise_badarg(ctx);
    };
    let mp = alloc_nursery(ctx, 3);
    unsafe {
        *mp = (2 << 8) | KIND_TUPLE;
        *mp.add(1) = atom_intern(b"mana_re");
        *mp.add(2) = ((idx as u64) << 3) | TAG_SMALL;
    }
    mp as u64
}

#[no_mangle]
pub extern "C" fn mana_rt_re_compile(ctx: *mut ProcCtx, pat: u64, opts: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let (fl, _) = match parse_re_opts(opts, ReCall::Compile) {
        Ok(o) => o,
        Err(e) => return raise_re_opt(ctx, e),
    };
    let Some(srcb) = term_to_source(ctx, pat) else {
        return raise_badarg(ctx);
    };
    let Ok(srcs) = String::from_utf8(srcb) else {
        return raise_badarg(ctx);
    };
    match re_intern(&srcs, fl) {
        Ok(idx) => {
            let inner = alloc_nursery(ctx, 3);
            unsafe {
                *inner = (2 << 8) | KIND_TUPLE;
                *inner.add(1) = atom_intern(b"mana_re");
                *inner.add(2) = ((idx as u64) << 3) | TAG_SMALL;
            }
            let saved = ctx.roots_head;
            let mut fr = [0u64, 1, inner as u64];
            fr[0] = saved;
            ctx.roots_head = fr.as_ptr() as u64;
            let t = alloc_nursery(ctx, 3);
            ctx.roots_head = saved;
            unsafe {
                *t = (2 << 8) | KIND_TUPLE;
                *t.add(1) = known().ok;
                *t.add(2) = fr[2];
            }
            t as u64
        }
        Err(msg) => {
            let saved = ctx.roots_head;
            let mut fr = [0u64, 2, 0, 0];
            fr[0] = saved;
            ctx.roots_head = fr.as_ptr() as u64;
            fr[2] = bytes_to_charlist(ctx, msg.as_bytes());
            let inner = alloc_nursery(ctx, 3);
            unsafe {
                *inner = (2 << 8) | KIND_TUPLE;
                *inner.add(1) = fr[2];
                *inner.add(2) = TAG_SMALL;
            }
            fr[3] = inner as u64;
            let t = alloc_nursery(ctx, 3);
            ctx.roots_head = saved;
            unsafe {
                *t = (2 << 8) | KIND_TUPLE;
                *t.add(1) = atom_error();
                *t.add(2) = fr[3];
            }
            t as u64
        }
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_re_inspect(ctx: *mut ProcCtx, pat: u64, _what: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let idx = match re_resolve(ctx, pat, ReFlags::default()) {
        Ok(i) => i,
        Err(_) => return raise_badarg(ctx),
    };
    let names: Vec<String> = {
        let guard = RE_TABLE.lock().unwrap();
        guard.as_ref().unwrap().regexes[idx]
            .capture_names()
            .flatten()
            .map(|s| s.to_string())
            .collect()
    };
    let mut sorted = names;
    sorted.sort();
    let saved = ctx.roots_head;
    let mut fr = [0u64, 2, NIL, 0];
    fr[0] = saved;
    ctx.roots_head = fr.as_ptr() as u64;
    for n in sorted.iter().rev() {
        fr[3] = bytes_to_new_bin(ctx, n.as_bytes());
        let cell = alloc_nursery(ctx, 2);
        unsafe {
            *cell = fr[3];
            *cell.add(1) = fr[2];
        }
        fr[2] = cell as u64 | TAG_CONS;
        fr[3] = 0;
    }
    let t = alloc_nursery(ctx, 3);
    ctx.roots_head = saved;
    unsafe {
        *t = (2 << 8) | KIND_TUPLE;
        *t.add(1) = atom_intern(b"namelist");
        *t.add(2) = fr[2];
    }
    t as u64
}
