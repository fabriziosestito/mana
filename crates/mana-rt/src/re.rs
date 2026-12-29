//! Erlang's `re` on PCRE2, the engine that OTP 28 uses. The semantics follow
//! `erl_bif_re.c`, and `urun` and `grun` in `re.erl`.
//!
//! TODO(pcre2): pcre2-sys bundles 10.46 and OTP 28 has 10.47, which reports the
//! position of some compile errors one character later.

use super::*;
use pcre2_sys::*;
use rustc_hash::FxHashMap;

// .cargo/config.toml sets this. Without it pcre2-sys can pick a system
// libpcre2, and the static runtime then lacks the symbols.
const _: &str = env!("PCRE2_SYS_STATIC", "build inside the mana workspace");

/// The limits that OTP builds its PCRE2 with.
const MATCH_LIMIT: u32 = 10_000_000;
const PARENS_NEST_LIMIT: u32 = 10_000;

const UNSET: usize = usize::MAX;

#[derive(Default, Clone, Copy, PartialEq, Eq, Hash)]
struct CompileOpts {
    flags: u32,
    /// A PCRE2_NEWLINE_* value, or 0 for the default.
    newline: u32,
    /// A PCRE2_BSR_* value, or 0 for the default.
    bsr: u32,
}

/// A compiled pattern. It lives forever, because a handle in a term is only
/// an index and the collector does not report dead handles.
struct Code {
    raw: *mut pcre2_code_8,
    /// False on a platform without PCRE2 JIT support.
    jit: bool,
    groups: u32,
    unicode: bool,
    dupnames: bool,
    newline: u32,
    bsr: u32,
    /// Group numbers and names, sorted by name.
    names: Vec<(i32, Vec<u8>)>,
}

// PCRE2 never writes to a code block after the compile calls.
unsafe impl Send for Code {}
unsafe impl Sync for Code {}

#[derive(Default)]
struct ReTable {
    by_source: FxHashMap<CompileOpts, FxHashMap<Vec<u8>, usize>>,
    codes: Vec<&'static Code>,
}

static RE_TABLE: std::sync::Mutex<Option<ReTable>> = std::sync::Mutex::new(None);

struct CompileError {
    message: Vec<u8>,
    position: usize,
}

impl Code {
    fn compile(source: &[u8], opts: CompileOpts) -> Result<Code, CompileError> {
        let (mut errcode, mut position) = (0, 0);
        let raw = unsafe {
            let cctx = pcre2_compile_context_create_8(std::ptr::null_mut());
            pcre2_set_parens_nest_limit_8(cctx, PARENS_NEST_LIMIT);
            if opts.newline != 0 {
                pcre2_set_newline_8(cctx, opts.newline);
            }
            if opts.bsr != 0 {
                pcre2_set_bsr_8(cctx, opts.bsr);
            }
            let raw = pcre2_compile_8(
                source.as_ptr(),
                source.len(),
                opts.flags,
                &mut errcode,
                &mut position,
                cctx,
            );
            pcre2_compile_context_free_8(cctx);
            raw
        };
        if raw.is_null() {
            let mut buf = [0u8; 256];
            let n = unsafe { pcre2_get_error_message_8(errcode, buf.as_mut_ptr(), buf.len()) };
            return Err(CompileError {
                message: buf[..usize::try_from(n).unwrap_or(0)].to_vec(),
                position,
            });
        }
        let jit = unsafe { pcre2_jit_compile_8(raw, PCRE2_JIT_COMPLETE) } == 0;
        let info = |what: u32| {
            let mut v = 0u32;
            unsafe { pcre2_pattern_info_8(raw, what, &mut v as *mut u32 as *mut libc::c_void) };
            v
        };
        let mut table: *const u8 = std::ptr::null();
        unsafe {
            pcre2_pattern_info_8(
                raw,
                PCRE2_INFO_NAMETABLE,
                &mut table as *mut *const u8 as *mut libc::c_void,
            )
        };
        let entry_size = info(PCRE2_INFO_NAMEENTRYSIZE) as usize;
        let names = (0..info(PCRE2_INFO_NAMECOUNT) as usize)
            .map(|i| {
                let e =
                    unsafe { std::slice::from_raw_parts(table.add(i * entry_size), entry_size) };
                (
                    i32::from(u16::from_be_bytes([e[0], e[1]])),
                    c_str(&e[2..]).to_vec(),
                )
            })
            .collect();
        Ok(Code {
            raw,
            jit,
            groups: info(PCRE2_INFO_CAPTURECOUNT) + 1,
            unicode: opts.flags & PCRE2_UTF != 0,
            dupnames: info(PCRE2_INFO_ALLOPTIONS) & PCRE2_DUPNAMES != 0,
            newline: info(PCRE2_INFO_NEWLINE),
            bsr: info(PCRE2_INFO_BSR),
            names,
        })
    }

    fn crlf(&self) -> bool {
        matches!(
            self.newline,
            PCRE2_NEWLINE_ANY | PCRE2_NEWLINE_CRLF | PCRE2_NEWLINE_ANYCRLF
        )
    }

    /// The `namelist` of re:inspect/2.
    fn name_list(&self) -> Vec<&[u8]> {
        let mut names: Vec<&[u8]> = self.names.iter().map(|(_, n)| &n[..]).collect();
        if self.dupnames {
            names.dedup();
        }
        names
    }

    /// Appends the group ids of `name`. See `Capture::Groups` for the format.
    fn push_named(&self, name: &[u8], out: &mut Vec<i32>) {
        let ids = self
            .names
            .iter()
            .filter(|(_, n)| n == name)
            .map(|&(i, _)| i);
        match ids.clone().count() {
            0 => out.push(-1),
            1 => out.extend(ids),
            // (?J) inside a pattern compiled without dupnames.
            _ if !self.dupnames => out.push(PCRE2_ERROR_NOUNIQUESUBSTRING),
            n => {
                out.push(-(n as i32));
                out.extend(ids);
            }
        }
    }

    /// pcre2_serialize_encode output, for an exported pattern.
    fn encode(&self) -> Vec<u8> {
        let (mut bytes, mut len) = (std::ptr::null_mut(), 0);
        let mut raw = self.raw as *const pcre2_code_8;
        unsafe {
            let n =
                pcre2_serialize_encode_8(&mut raw, 1, &mut bytes, &mut len, std::ptr::null_mut());
            assert_eq!(n, 1, "pcre2_serialize_encode failed");
            let out = std::slice::from_raw_parts(bytes, len).to_vec();
            pcre2_serialize_free_8(bytes);
            out
        }
    }
}

fn c_str(bytes: &[u8]) -> &[u8] {
    bytes.split(|&b| b == 0).next().unwrap_or(&[])
}

fn find_code(source: &[u8], opts: CompileOpts) -> Option<(usize, &'static Code)> {
    let guard = RE_TABLE.lock().unwrap();
    let table = guard.as_ref()?;
    let &idx = table.by_source.get(&opts)?.get(source)?;
    Some((idx, table.codes[idx]))
}

fn intern_code(source: &[u8], opts: CompileOpts) -> Result<(usize, &'static Code), CompileError> {
    if let Some(found) = find_code(source, opts) {
        return Ok(found);
    }
    let code: &'static Code = Box::leak(Box::new(Code::compile(source, opts)?));
    let mut guard = RE_TABLE.lock().unwrap();
    let table = guard.get_or_insert_with(Default::default);
    table.codes.push(code);
    let idx = table.codes.len() - 1;
    let by_source = table.by_source.entry(opts).or_default();
    by_source.insert(source.to_vec(), idx);
    Ok((idx, code))
}

/// The code of a `{re_pattern, Groups, Unicode, Crlf, Index}` handle.
fn handle_code(t: u64) -> Option<&'static Code> {
    let &[tag, _, _, _, idx] = tuple_elems(t)? else {
        return None;
    };
    if !is_atom(tag, b"re_pattern") {
        return None;
    }
    let idx = usize::try_from(small_int(idx)?).ok()?;
    RE_TABLE.lock().unwrap().as_ref()?.codes.get(idx).copied()
}

fn handle_term(ctx: &mut ProcCtx, idx: usize, code: &Code) -> u64 {
    let tag = atom_intern(b"re_pattern");
    let small = |n: usize| ((n as u64) << 3) | TAG_SMALL;
    let t = alloc_nursery(ctx, 6);
    unsafe {
        *t = (5 << 8) | KIND_TUPLE;
        *t.add(1) = tag;
        *t.add(2) = small(code.groups as usize - 1);
        *t.add(3) = small(code.unicode as usize);
        *t.add(4) = small(code.crlf() as usize);
        *t.add(5) = small(idx);
    }
    t as u64
}

fn is_atom(t: u64, name: &[u8]) -> bool {
    t & TAG_MASK == TAG_ATOM && atom_bytes(t) == name
}

fn small_int(t: u64) -> Option<i64> {
    (t & TAG_MASK == TAG_SMALL).then_some(t as i64 >> 3)
}

/// An integer option, in the range that BEAM accepts.
fn c_int(t: u64) -> Option<i32> {
    small_int(t)
        .and_then(|v| i32::try_from(v).ok())
        .filter(|&v| v >= 0)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CaptureType {
    Index,
    Binary,
    List,
}

fn capture_type(t: u64) -> Option<CaptureType> {
    if t & TAG_MASK != TAG_ATOM {
        return None;
    }
    match atom_bytes(t) {
        b"index" => Some(CaptureType::Index),
        b"binary" => Some(CaptureType::Binary),
        b"list" => Some(CaptureType::List),
        _ => None,
    }
}

#[derive(Default)]
struct ReOpts {
    compile: CompileOpts,
    /// Option bits for pcre2_match.
    matching: u32,
    /// The value spec of the last `capture` option. It is a term.
    capture: Option<u64>,
    /// The type of the last `capture` option, `index` for a pair. None is invalid.
    capture_type: Option<CaptureType>,
    /// The type of the last `capture` triple. The parts of re that BEAM writes in
    /// Erlang keep it when a `capture` pair follows.
    triple_type: Option<CaptureType>,
    offset: usize,
    match_limit: Option<u32>,
    depth_limit: Option<u32>,
    global: bool,
    export: bool,
    report_errors: bool,
    /// Some option is not valid for a pattern that is already compiled.
    compile_only: bool,
    /// Some option is not valid for re:compile/2.
    run_only: bool,
}

fn parse_opts(mut list: u64) -> Option<ReOpts> {
    let mut o = ReOpts {
        capture_type: Some(CaptureType::Index),
        triple_type: Some(CaptureType::Index),
        ..Default::default()
    };
    while list & TAG_MASK == TAG_CONS {
        let cell = (list & !TAG_MASK) as *const u64;
        let opt = unsafe { *cell };
        list = unsafe { *cell.add(1) };
        if opt & TAG_MASK == TAG_ATOM {
            parse_atom_opt(&mut o, atom_bytes(opt))?;
            continue;
        }
        match *tuple_elems(opt)? {
            [tag, spec, ty] if is_atom(tag, b"capture") => {
                o.capture = Some(spec);
                o.capture_type = capture_type(ty);
                o.triple_type = o.capture_type;
                o.run_only = true;
            }
            [tag, value] if tag & TAG_MASK == TAG_ATOM => match atom_bytes(tag) {
                b"capture" => {
                    o.capture = Some(value);
                    o.capture_type = Some(CaptureType::Index);
                    o.run_only = true;
                }
                b"offset" => {
                    o.offset = usize::try_from(c_int(value)?).ok()?;
                    o.run_only = true;
                }
                b"match_limit" => {
                    o.match_limit = Some(u32::try_from(c_int(value)?).ok()?);
                    o.run_only = true;
                }
                b"match_limit_recursion" => {
                    o.depth_limit = Some(u32::try_from(c_int(value)?).ok()?);
                    o.run_only = true;
                }
                b"newline" if value & TAG_MASK == TAG_ATOM => {
                    o.compile.newline = match atom_bytes(value) {
                        b"cr" => PCRE2_NEWLINE_CR,
                        b"lf" => PCRE2_NEWLINE_LF,
                        b"crlf" => PCRE2_NEWLINE_CRLF,
                        b"nul" => PCRE2_NEWLINE_NUL,
                        b"any" => PCRE2_NEWLINE_ANY,
                        b"anycrlf" => PCRE2_NEWLINE_ANYCRLF,
                        _ => return None,
                    }
                }
                _ => return None,
            },
            _ => return None,
        }
    }
    (list == NIL).then_some(o)
}

fn parse_atom_opt(o: &mut ReOpts, name: &[u8]) -> Option<()> {
    let compile_flag = match name {
        b"caseless" => PCRE2_CASELESS,
        b"dollar_endonly" => PCRE2_DOLLAR_ENDONLY,
        b"dotall" => PCRE2_DOTALL,
        b"dupnames" => PCRE2_DUPNAMES,
        b"extended" => PCRE2_EXTENDED,
        b"firstline" => PCRE2_FIRSTLINE,
        b"multiline" => PCRE2_MULTILINE,
        b"never_utf" => PCRE2_NEVER_UTF,
        b"no_auto_capture" => PCRE2_NO_AUTO_CAPTURE,
        b"no_start_optimize" => PCRE2_NO_START_OPTIMIZE,
        b"ucp" => PCRE2_UCP,
        b"ungreedy" => PCRE2_UNGREEDY,
        b"unicode" => PCRE2_UTF,
        _ => 0,
    };
    if compile_flag != 0 {
        o.compile.flags |= compile_flag;
        o.compile_only = true;
        return Some(());
    }
    let match_flag = match name {
        b"notbol" => PCRE2_NOTBOL,
        b"noteol" => PCRE2_NOTEOL,
        b"notempty" => PCRE2_NOTEMPTY,
        b"notempty_atstart" => PCRE2_NOTEMPTY_ATSTART,
        _ => 0,
    };
    if match_flag != 0 {
        o.matching |= match_flag;
        o.run_only = true;
        return Some(());
    }
    match name {
        b"anchored" => {
            o.compile.flags |= PCRE2_ANCHORED;
            o.matching |= PCRE2_ANCHORED;
        }
        b"bsr_anycrlf" => o.compile.bsr = PCRE2_BSR_ANYCRLF,
        b"bsr_unicode" => o.compile.bsr = PCRE2_BSR_UNICODE,
        b"global" => {
            o.global = true;
            o.run_only = true;
        }
        b"report_errors" => {
            o.report_errors = true;
            o.run_only = true;
        }
        b"export" => {
            o.export = true;
            o.compile_only = true;
        }
        _ => return None,
    }
    Some(())
}

fn is_binary(t: u64) -> bool {
    bin_parts(t).is_some()
}

/// The bytes of a pattern or a subject. `unicode` accepts what
/// unicode:characters_to_binary/1 accepts, but does not check a binary.
fn text_bytes(t: u64, unicode: bool) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    if unicode && !is_binary(t) {
        chardata_flatten(t, &mut out).ok()?;
        std::str::from_utf8(&out).ok()?;
    } else {
        iolist_flatten(t, &mut out).ok()?;
    }
    Some(out)
}

/// The groups of a match that the caller gets.
enum Capture {
    None,
    /// All groups up to the last one that matched.
    All,
    /// Group ids. -1 is an unknown group. A smaller number -N stands before N
    /// ids that share a name, and selects the first of them that is set.
    Groups(Vec<i32>),
}

/// (start, length) in bytes. The start is UNSET for a group with no match.
type Span = (usize, usize);

impl Capture {
    /// The second value is the number of leading groups to remove from the
    /// result. The `global` loop needs group 0, so it is always present there.
    fn resolve(spec: u64, code: &Code, global: bool) -> Option<(Capture, usize)> {
        let mut ids = if global { vec![0] } else { Vec::new() };
        let strip = ids.len();
        if spec & TAG_MASK == TAG_ATOM {
            match atom_bytes(spec) {
                b"all" => return Some((Capture::All, 0)),
                b"all_but_first" => return Some((Capture::All, 1)),
                b"first" => return Some((Capture::Groups(vec![0]), 0)),
                b"none" => return Some((Capture::None, 0)),
                b"all_names" if code.names.is_empty() => return Some((Capture::None, 0)),
                b"all_names" if global || code.dupnames => {
                    for name in code.name_list() {
                        code.push_named(name, &mut ids);
                    }
                }
                b"all_names" => ids.extend(code.names.iter().map(|&(id, _)| id)),
                _ => return None,
            }
        } else if spec == NIL {
            return Some((Capture::None, 0));
        } else {
            push_listed(spec, code, &mut ids)?;
        }
        Some((Capture::Groups(ids), strip))
    }

    fn select(&self, m: &MatchData, matched: usize) -> Vec<Span> {
        let span = |g: i32| match usize::try_from(g) {
            Ok(g) if g < matched => m.span(g),
            _ => (UNSET, 0),
        };
        let ids = match self {
            Capture::None => return Vec::new(),
            Capture::All => return (0..matched).map(|g| m.span(g)).collect(),
            Capture::Groups(ids) => ids,
        };
        let mut out = Vec::with_capacity(ids.len());
        let mut i = 0;
        while i < ids.len() {
            if ids[i] >= -1 {
                out.push(span(ids[i]));
                i += 1;
                continue;
            }
            let end = i + 1 + ids[i].unsigned_abs() as usize;
            let same_name = &ids[i + 1..end.min(ids.len())];
            let set = same_name.iter().map(|&g| span(g)).find(|s| s.0 != UNSET);
            out.push(set.unwrap_or((UNSET, 0)));
            i = end;
        }
        out
    }
}

fn push_listed(mut list: u64, code: &Code, ids: &mut Vec<i32>) -> Option<()> {
    while list & TAG_MASK == TAG_CONS {
        let cell = (list & !TAG_MASK) as *const u64;
        let item = unsafe { *cell };
        list = unsafe { *cell.add(1) };
        if let Some(id) = c_int(item) {
            ids.push(id);
        } else if item & TAG_MASK == TAG_ATOM {
            code.push_named(c_str(atom_bytes(item)), ids);
        } else if is_binary(item) || item & TAG_MASK == TAG_CONS {
            code.push_named(c_str(&text_bytes(item, false)?), ids);
        } else {
            return None;
        }
    }
    (list == NIL).then_some(())
}

/// What a match writes to. It is never shared between threads.
struct MatchData {
    raw: *mut pcre2_match_data_8,
    limits: *mut pcre2_match_context_8,
    ovector: *const usize,
    groups: u32,
}

thread_local! {
    /// The match data of the last run on this scheduler.
    static SPARE: std::cell::Cell<Option<MatchData>> = const { std::cell::Cell::new(None) };
}

/// Match data with a larger backtracking buffer than this is not kept.
const SPARE_MAX_BYTES: usize = 256 * 1024;

impl MatchData {
    fn take(groups: u32) -> MatchData {
        if let Some(spare) = SPARE.take().filter(|s| s.groups >= groups) {
            return spare;
        }
        unsafe {
            let raw = pcre2_match_data_create_8(groups, std::ptr::null_mut());
            let limits = pcre2_match_context_create_8(std::ptr::null_mut());
            assert!(!raw.is_null() && !limits.is_null(), "out of memory");
            MatchData {
                raw,
                limits,
                ovector: pcre2_get_ovector_pointer_8(raw),
                groups,
            }
        }
    }

    fn give_back(self) {
        if unsafe { pcre2_get_match_data_heapframes_size_8(self.raw) } <= SPARE_MAX_BYTES {
            SPARE.set(Some(self));
        }
    }

    fn set_limits(&self, matches: u32, depth: u32) {
        unsafe {
            pcre2_set_match_limit_8(self.limits, matches);
            pcre2_set_depth_limit_8(self.limits, depth);
        }
    }

    fn span(&self, group: usize) -> Span {
        let ovector = unsafe { std::slice::from_raw_parts(self.ovector.add(2 * group), 2) };
        (ovector[0], ovector[1].wrapping_sub(ovector[0]))
    }
}

impl Drop for MatchData {
    fn drop(&mut self) {
        unsafe {
            pcre2_match_context_free_8(self.limits);
            pcre2_match_data_free_8(self.raw);
        }
    }
}

enum Outcome {
    Match(Vec<Span>),
    NoMatch,
    /// The atom of an {error, Limit} result.
    Limit(&'static [u8]),
    /// The reason of an error exception.
    Raise(&'static [u8]),
}

struct Matcher<'a> {
    code: &'static Code,
    subject: &'a [u8],
    data: MatchData,
    capture: Capture,
    flags: u32,
    match_limit: Option<u32>,
    depth_limit: Option<u32>,
    report_errors: bool,
}

impl Matcher<'_> {
    fn exec(&self, offset: usize, flags: u32) -> Outcome {
        let call = |flags: u32, match_limit: u32| unsafe {
            let depth_limit = self.depth_limit.unwrap_or(MATCH_LIMIT);
            self.data.set_limits(match_limit, depth_limit);
            pcre2_match_8(
                self.code.raw,
                self.subject.as_ptr(),
                self.subject.len(),
                offset,
                flags,
                self.data.raw,
                self.data.limits,
            )
        };
        let flags = self.flags | flags;
        // BEAM always interprets, so the interpreter decides when a limit is
        // reached. The JIT counts an iterator once, not once for each
        // character that it gives back, so it stops early enough to stay
        // below the limit of the interpreter.
        let mut rc = PCRE2_ERROR_MATCHLIMIT;
        if self.code.jit
            && flags & PCRE2_ANCHORED == 0
            && self.match_limit.is_none()
            && self.depth_limit.is_none()
        {
            let chars = self.subject.len().saturating_sub(offset) + 1;
            rc = call(flags, (MATCH_LIMIT as usize / chars).max(1) as u32);
        }
        if matches!(rc, PCRE2_ERROR_MATCHLIMIT | PCRE2_ERROR_JIT_STACKLIMIT) {
            let match_limit = self.match_limit.unwrap_or(MATCH_LIMIT);
            rc = call(flags | PCRE2_NO_JIT, match_limit);
        }
        match rc {
            1.. => Outcome::Match(self.capture.select(&self.data, rc as usize)),
            PCRE2_ERROR_MATCHLIMIT if self.report_errors => Outcome::Limit(b"match_limit"),
            PCRE2_ERROR_DEPTHLIMIT if self.report_errors => {
                Outcome::Limit(b"match_limit_recursion")
            }
            PCRE2_ERROR_NOMATCH
            | PCRE2_ERROR_MATCHLIMIT
            | PCRE2_ERROR_DEPTHLIMIT
            | PCRE2_ERROR_HEAPLIMIT
            | PCRE2_ERROR_RECURSELOOP => Outcome::NoMatch,
            PCRE2_ERROR_UTF8_ERR21..=PCRE2_ERROR_UTF8_ERR1
            | PCRE2_ERROR_BADUTFOFFSET
            | PCRE2_ERROR_BADOFFSET => Outcome::Raise(b"badarg"),
            _ => Outcome::Raise(b"internal_error"),
        }
    }

    /// `loopexec` of re.erl. The result is Err for a limit or an exception.
    fn exec_global(&self, mut offset: usize) -> Result<Vec<Vec<Span>>, Outcome> {
        // Each match, with the longer match that BEAM found at the same offset
        // when the first one was empty.
        let mut steps: Vec<(Vec<Span>, Option<Vec<Span>>)> = Vec::new();
        let mut utf_checked = 0;
        while offset <= self.subject.len() {
            let found = match self.exec(offset, utf_checked) {
                Outcome::Match(m) => m,
                Outcome::NoMatch => break,
                other => return Err(other),
            };
            utf_checked = PCRE2_NO_UTF_CHECK;
            let (start, len) = found[0];
            if len > 0 {
                offset = start + len;
                steps.push((found, None));
                continue;
            }
            let retry = utf_checked | PCRE2_NOTEMPTY_ATSTART | PCRE2_ANCHORED;
            let longer = match self.exec(offset, retry) {
                Outcome::Match(m) if m != found => Some(m),
                Outcome::Match(_) | Outcome::NoMatch => None,
                other => return Err(other),
            };
            offset = match &longer {
                Some(m) if m[0].1 > 0 => start + m[0].1,
                _ if offset == start || start == self.subject.len() => self.next_char(start),
                _ => start,
            };
            steps.push((found, longer));
        }
        let mut out: Vec<Vec<Span>> = Vec::with_capacity(steps.len());
        for (found, longer) in steps.into_iter().rev() {
            out.extend(longer);
            if out.last() == Some(&found) {
                out.pop();
            }
            out.push(found);
        }
        out.reverse();
        Ok(out)
    }

    fn next_char(&self, at: usize) -> usize {
        let rest = &self.subject[at..];
        if self.code.crlf() && rest.starts_with(b"\r\n") {
            return at + 2;
        }
        at + match rest.first() {
            Some(0xc0..=0xdf) if self.code.unicode => 2,
            Some(0xe0..=0xef) if self.code.unicode => 3,
            Some(0xf0..=0xf7) if self.code.unicode => 4,
            _ => 1,
        }
    }
}

fn raise(ctx: &mut ProcCtx, reason: &[u8]) -> u64 {
    if reason == b"badarg" {
        return raise_badarg(ctx);
    }
    ctx.exc_class = atom_error();
    ctx.exc_reason = atom_intern(reason);
    EXC_SENTINEL
}

fn tuple(ctx: &mut ProcCtx, elems: &[u64]) -> u64 {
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

/// {Message, Position}
fn compile_error_term(ctx: &mut ProcCtx, e: &CompileError) -> u64 {
    let message = bytes_to_charlist(ctx, &e.message);
    tuple(ctx, &[message, ((e.position as u64) << 3) | TAG_SMALL])
}

/// unicode:characters_to_list/1. A \C can split a character.
fn characters_to_list(ctx: &mut ProcCtx, bytes: &[u8]) -> u64 {
    let Err(e) = std::str::from_utf8(bytes) else {
        return utf8_to_codepoint_list(ctx, bytes);
    };
    let (valid, rest) = bytes.split_at(e.valid_up_to());
    let tag: &[u8] = match e.error_len() {
        None => b"incomplete",
        Some(_) => b"error",
    };
    let mut roots = Roots::new(ctx);
    let list = utf8_to_codepoint_list(roots.ctx, valid);
    let list = roots.push(list);
    let rest = bytes_to_new_bin(roots.ctx, rest);
    let elems = [atom_intern(tag), roots.get(list), rest];
    tuple(roots.ctx, &elems)
}

/// The list of captures of one match. `subject` is the root slot of a binary with
/// the subject, which the type index does not need.
fn captures_term(
    roots: &mut Roots,
    subject: usize,
    spans: &[Span],
    ty: CaptureType,
    unicode: bool,
) -> u64 {
    let base = roots.len();
    let list = roots.push(NIL);
    for &(start, len) in spans.iter().rev() {
        let item = match ty {
            CaptureType::Index => {
                let start = if start == UNSET { -1 } else { start as i64 };
                let t = alloc_nursery(roots.ctx, 3);
                unsafe {
                    *t = (2 << 8) | KIND_TUPLE;
                    *t.add(1) = ((start << 3) as u64) | TAG_SMALL;
                    *t.add(2) = ((len as u64) << 3) | TAG_SMALL;
                }
                t as u64
            }
            CaptureType::Binary if len == 0 => bytes_to_new_bin(roots.ctx, b""),
            CaptureType::Binary => {
                let subject = roots.get(subject);
                mana_rt_bin_slice(roots.ctx, subject, start as u64, len as i64)
            }
            CaptureType::List if len == 0 => NIL,
            CaptureType::List => {
                let bytes = bin_bytes(roots.ctx, roots.get(subject))[start..start + len].to_vec();
                if unicode {
                    characters_to_list(roots.ctx, &bytes)
                } else {
                    bytes_to_charlist(roots.ctx, &bytes)
                }
            }
        };
        roots.prepend(list, item);
    }
    let out = roots.get(list);
    roots.truncate(base);
    out
}

#[no_mangle]
pub extern "C" fn mana_rt_re_run(ctx: *mut ProcCtx, subject: u64, pat: u64, opts: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    // Everything up to the end of the matching works on borrowed terms, so it
    // must not allocate one.
    let Some(o) = parse_opts(opts).filter(|o| !o.export) else {
        return raise_badarg(ctx);
    };
    let compiled = tuple_elems(pat).is_some_and(|t| t.len() == 5);
    let mut owned = None;
    let code = if compiled {
        let Some(code) = handle_code(pat).filter(|_| !o.compile_only) else {
            return raise_badarg(ctx);
        };
        code
    } else {
        let unicode = o.compile.flags & PCRE2_UTF != 0;
        if unicode && !is_binary(subject) {
            owned = text_bytes(subject, true);
            if owned.is_none() {
                return raise_badarg(ctx);
            }
        }
        let Some(source) = text_bytes(pat, unicode) else {
            return raise_badarg(ctx);
        };
        match intern_code(&source, o.compile) {
            Ok((_, code)) => code,
            Err(e) if o.report_errors => {
                let e = compile_error_term(ctx, &e);
                let e = tuple(ctx, &[atom_intern(b"compile"), e]);
                return tuple(ctx, &[atom_error(), e]);
            }
            Err(_) => return raise_badarg(ctx),
        }
    };

    // BEAM handles these cases in Erlang (urun, grun). An invalid type is not
    // an error there, except that grun has no clause for it.
    let in_erlang = o.global
        || (code.unicode
            && (!is_binary(subject)
                || (!compiled && !is_binary(pat))
                || o.capture_type == Some(CaptureType::List)));
    let ty = if in_erlang {
        o.triple_type
    } else {
        o.capture_type
    };
    if ty.is_none() && !in_erlang {
        return raise_badarg(ctx);
    }

    if owned.is_none() && !is_binary(subject) {
        owned = text_bytes(subject, code.unicode);
        if owned.is_none() {
            return raise_badarg(ctx);
        }
    }
    let bytes = owned.as_deref().unwrap_or_else(|| bin_bytes(ctx, subject));

    let past_end = o.global && o.offset > bytes.len();
    let spec = o.capture.unwrap_or_else(|| atom_intern(b"all"));
    let (capture, strip) = match Capture::resolve(spec, code, o.global) {
        Some(found) => found,
        // grun looks at the ids only when it runs the first match.
        None if past_end && spec & TAG_MASK == TAG_CONS => return atom_intern(b"nomatch"),
        None => return raise_badarg(ctx),
    };
    if past_end {
        return atom_intern(b"nomatch");
    }
    // grun compiles first and then runs with the same options, so an option
    // that disagrees with a (*CRLF) in the pattern is an error there too.
    if (compiled || o.global)
        && ((o.compile.newline != 0 && o.compile.newline != code.newline)
            || (o.compile.bsr != 0 && o.compile.bsr != code.bsr))
    {
        return raise_badarg(ctx);
    }
    let wants_none = matches!(capture, Capture::None);
    let matcher = Matcher {
        code,
        subject: bytes,
        data: MatchData::take(code.groups),
        capture: match capture {
            Capture::None => Capture::Groups(vec![0]),
            capture => capture,
        },
        flags: o.matching,
        match_limit: o.match_limit,
        depth_limit: o.depth_limit,
        report_errors: o.report_errors,
    };
    let result = if o.global {
        matcher.exec_global(o.offset)
    } else {
        match matcher.exec(o.offset, 0) {
            Outcome::Match(m) => Ok(vec![m]),
            Outcome::NoMatch => Ok(Vec::new()),
            other => Err(other),
        }
    };
    matcher.data.give_back();
    let matches = match result {
        Ok(m) => m,
        Err(Outcome::Limit(limit)) => return tuple(ctx, &[atom_error(), atom_intern(limit)]),
        Err(Outcome::Raise(reason)) => return raise(ctx, reason),
        Err(_) => unreachable!(),
    };
    if matches.is_empty() {
        return atom_intern(b"nomatch");
    }
    if wants_none {
        return atom_intern(b"match");
    }
    let ty = match ty {
        Some(ty) => ty,
        None if o.global => return raise(ctx, b"function_clause"),
        None => CaptureType::Index,
    };

    let mut roots = Roots::new(ctx);
    let subject = roots.push(if owned.is_some() { NIL } else { subject });
    if let (Some(bytes), true) = (&owned, ty != CaptureType::Index) {
        let bin = bytes_to_new_bin(roots.ctx, bytes);
        roots.set(subject, bin);
    }
    let payload = if o.global {
        let list = roots.push(NIL);
        for m in matches.iter().rev() {
            let item = captures_term(&mut roots, subject, &m[strip..], ty, code.unicode);
            roots.prepend(list, item);
        }
        roots.get(list)
    } else {
        captures_term(&mut roots, subject, &matches[0][strip..], ty, code.unicode)
    };
    tuple(roots.ctx, &[atom_intern(b"match"), payload])
}

#[no_mangle]
pub extern "C" fn mana_rt_re_compile(ctx: *mut ProcCtx, pat: u64, opts: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some(o) = parse_opts(opts).filter(|o| !o.run_only) else {
        return raise_badarg(ctx);
    };
    let Some(source) = text_bytes(pat, o.compile.flags & PCRE2_UTF != 0) else {
        return raise_badarg(ctx);
    };
    match intern_code(&source, o.compile) {
        Ok((_, code)) if o.export => export_term(ctx, code, &source, opts),
        Ok((idx, code)) => {
            let handle = handle_term(ctx, idx, code);
            tuple(ctx, &[known().ok, handle])
        }
        Err(e) => {
            let e = compile_error_term(ctx, &e);
            tuple(ctx, &[atom_error(), e])
        }
    }
}

// The header of an exported pattern: the title, a CRC of the encoded pattern
// (big endian), the version of this format, and the unicode flag.
const EXPORT_TITLE: &[u8] = b"re-PCRE2";
const EXPORT_VERSION: u8 = 1;
const EXPORT_HEADER_LEN: usize = 14;

/// {ok, {re_exported_pattern, Header, Source, Opts, Encoded}}
fn export_term(ctx: &mut ProcCtx, code: &Code, source: &[u8], opts: u64) -> u64 {
    let encoded = code.encode();
    let mut header = EXPORT_TITLE.to_vec();
    header.extend(crate::codec::crc32(&encoded).to_be_bytes());
    header.extend([EXPORT_VERSION, code.unicode as u8]);
    let mut roots = Roots::new(ctx);
    roots.push(opts);
    for bytes in [&header[..], source, &encoded[..]] {
        let bin = bytes_to_new_bin(roots.ctx, bytes);
        roots.push(bin);
    }
    let elems = [
        atom_intern(b"re_exported_pattern"),
        roots.get(1),
        roots.get(2),
        roots.get(0),
        roots.get(3),
    ];
    let exported = tuple(roots.ctx, &elems);
    tuple(roots.ctx, &[known().ok, exported])
}

/// re:import/1 compiles the source in the exported pattern. The encoded form
/// belongs to one PCRE2 version and one architecture.
#[no_mangle]
pub extern "C" fn mana_rt_re_import(ctx: *mut ProcCtx, exported: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    match import(ctx, exported) {
        Some((idx, code)) => handle_term(ctx, idx, code),
        None => raise_badarg(ctx),
    }
}

fn import(ctx: &ProcCtx, exported: u64) -> Option<(usize, &'static Code)> {
    let &[tag, header, source, opts, encoded] = tuple_elems(exported)? else {
        return None;
    };
    let header = bin_bytes(ctx, header);
    if !is_atom(tag, b"re_exported_pattern")
        || header.len() < EXPORT_HEADER_LEN
        || !header.starts_with(EXPORT_TITLE)
        || !is_binary(source)
    {
        return None;
    }
    let o = parse_opts(opts).filter(|o| !o.run_only)?;
    let source = bin_bytes(ctx, source);
    // Elixir imports a regex literal each time it evaluates it, so a known
    // pattern skips the checksum.
    if let Some(found) = find_code(source, o.compile) {
        return Some(found);
    }
    if header[12] == EXPORT_VERSION {
        let checksum = crate::codec::crc32(bin_bytes(ctx, encoded));
        if !is_binary(encoded) || header[8..12] != checksum.to_be_bytes() {
            return None;
        }
    }
    intern_code(source, o.compile).ok()
}

#[no_mangle]
pub extern "C" fn mana_rt_re_inspect(ctx: *mut ProcCtx, pat: u64, what: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some(code) = handle_code(pat).filter(|_| is_atom(what, b"namelist")) else {
        return raise_badarg(ctx);
    };
    let mut roots = Roots::new(ctx);
    let list = roots.push(NIL);
    for name in code.name_list().into_iter().rev() {
        let bin = bytes_to_new_bin(roots.ctx, name);
        roots.prepend(list, bin);
    }
    let elems = [atom_intern(b"namelist"), roots.get(list)];
    tuple(roots.ctx, &elems)
}
