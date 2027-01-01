use super::*;

/// The known-header table of erts. Each entry holds the atom text. The
/// position of an entry gives the index in the second element of the
/// http_header tuple.
pub(crate) const HTTP_FIELDS: &[&str] = &[
    "Cache-Control",
    "Connection",
    "Date",
    "Pragma",
    "Transfer-Encoding",
    "Upgrade",
    "Via",
    "Accept",
    "Accept-Charset",
    "Accept-Encoding",
    "Accept-Language",
    "Authorization",
    "From",
    "Host",
    "If-Modified-Since",
    "If-Match",
    "If-None-Match",
    "If-Range",
    "If-Unmodified-Since",
    "Max-Forwards",
    "Proxy-Authorization",
    "Range",
    "Referer",
    "User-Agent",
    "Age",
    "Location",
    "Proxy-Authenticate",
    "Public",
    "Retry-After",
    "Server",
    "Vary",
    "Warning",
    "Www-Authenticate",
    "Allow",
    "Content-Base",
    "Content-Encoding",
    "Content-Language",
    "Content-Length",
    "Content-Location",
    "Content-Md5",
    "Content-Range",
    "Content-Type",
    "Etag",
    "Expires",
    "Last-Modified",
    "Accept-Ranges",
    "Set-Cookie",
    "Set-Cookie2",
    "X-Forwarded-For",
    "Cookie",
    "Keep-Alive",
    "Proxy-Connection",
];

pub(crate) const HTTP_METHODS: &[&str] =
    &["OPTIONS", "GET", "HEAD", "POST", "PUT", "DELETE", "TRACE"];

pub(crate) fn canonical_field(name: &[u8]) -> Vec<u8> {
    // BEAM does not change a longer name.
    if name.len() > 50 {
        return name.to_vec();
    }
    let mut out = Vec::with_capacity(name.len());
    let mut start_of_token = true;
    for &b in name {
        if b == b'-' {
            out.push(b'-');
            // BEAM keeps the letter after a second dash in lower case.
            start_of_token = !start_of_token;
        } else if start_of_token {
            out.push(b.to_ascii_uppercase());
            start_of_token = false;
        } else {
            out.push(b.to_ascii_lowercase());
        }
    }
    out
}

pub(crate) fn small_of(v: i64) -> u64 {
    ((v << 3) as u64) | TAG_SMALL
}

#[derive(Default)]
struct PacketOptions {
    /// The largest body, or 0 for no limit.
    packet_size: usize,
    /// A longer line is cut, unless this is 0.
    line_length: usize,
    line_delimiter: Option<u8>,
}

impl PacketOptions {
    fn parse(opts: u64) -> Option<PacketOptions> {
        let mut options = PacketOptions::default();
        for option in list_items(opts)? {
            let (name, value) = option_pair(option)?;
            let value = small_int(value)?;
            match name {
                b"packet_size" => options.packet_size = u32::try_from(value).ok()? as usize,
                b"line_length" => options.line_length = u32::try_from(value).ok()? as usize,
                b"line_delimiter" => options.line_delimiter = Some(u8::try_from(value).ok()?),
                _ => return None,
            }
        }
        Some(options)
    }
}

/// The start of a packet with a length.
enum Frame {
    More,
    Invalid,
    /// The bytes before the body, those of the body, and those after it.
    Known {
        head: usize,
        body: usize,
        padding: usize,
    },
}

impl Frame {
    fn known(head: usize, body: usize) -> Frame {
        let padding = 0;
        Frame::Known {
            head,
            body,
            padding,
        }
    }
}

fn big_endian(bytes: &[u8]) -> usize {
    bytes.iter().fold(0, |n, &b| n << 8 | b as usize)
}

fn asn1_frame(bytes: &[u8]) -> Frame {
    let mut at = 1;
    if bytes.first().is_some_and(|tag| tag & 0x1f == 0x1f) {
        while bytes.get(at).is_some_and(|b| b & 0x80 != 0) {
            at += 1;
        }
        at += 1;
    }
    let Some(&length) = bytes.get(at) else {
        return Frame::More;
    };
    at += 1;
    if length & 0x80 == 0 {
        return Frame::known(at, length as usize);
    }
    let size = (length & 0x7f) as usize;
    match bytes.get(at..at + size) {
        None => Frame::More,
        _ if size > 4 => Frame::Invalid,
        Some(length) => Frame::known(at + size, big_endian(length)),
    }
}

/// The frame of a packet type with a header, or `None` for another type.
fn frame(ty: u64, bytes: &[u8]) -> Option<Frame> {
    let sized = |head: usize, body: &dyn Fn() -> Option<usize>| match bytes.len() >= head {
        false => Frame::More,
        true => body().map_or(Frame::Invalid, |body| Frame::known(head, body)),
    };
    if let Some(head @ (1 | 2 | 4)) = small_int(ty) {
        let head = head as usize;
        return Some(sized(head, &|| Some(big_endian(&bytes[..head]))));
    }
    if ty & TAG_MASK != TAG_ATOM {
        return None;
    }
    Some(match atom_bytes(ty) {
        b"asn1" => asn1_frame(bytes),
        b"tpkt" => sized(4, &|| {
            let total = big_endian(&bytes[2..4]);
            (bytes[0] == 3).then(|| total.checked_sub(4))?
        }),
        b"sunrm" => sized(4, &|| Some(big_endian(&bytes[..4]) & 0x7fff_ffff)),
        b"fcgi" => match bytes {
            [version, _, _, _, high, low, padding, _, ..] if *version == 1 => Frame::Known {
                head: 8,
                body: big_endian(&[*high, *low]),
                padding: *padding as usize,
            },
            _ => sized(8, &|| None),
        },
        b"cdr" => sized(12, &|| {
            let mut size = [bytes[8], bytes[9], bytes[10], bytes[11]];
            if bytes[6] & 1 != 0 {
                size.reverse();
            }
            bytes.starts_with(b"GIOP").then(|| big_endian(&size))
        }),
        b"ssl_tls" => sized(5, &|| match is_ssl2_hello(bytes) {
            true => (big_endian(&bytes[..2]) & 0x7fff).checked_sub(3),
            false => Some(big_endian(&bytes[3..5])),
        }),
        _ => return None,
    })
}

/// `<<1:1, Length:15, 1, Major, Minor, _/binary>>`, the client hello of SSL 2.
fn is_ssl2_hello(record: &[u8]) -> bool {
    record[0] & 0x80 != 0 && record[2] == 1
}

/// `{ssl_tls, [], ContentType, {Major, Minor}, Data}`. The hello of SSL 2 becomes a
/// handshake record of TLS with the type and the length of a client hello.
fn ssl_record(ctx: &mut ProcCtx, record: &[u8]) -> Promoted {
    const HANDSHAKE: u8 = 22;
    const CLIENT_HELLO: u8 = 1;
    let (content_type, version, data) = if is_ssl2_hello(record) {
        let hello = &record[3..];
        let mut data = (hello.len() as u32).to_be_bytes().to_vec();
        data[0] = CLIENT_HELLO;
        data.extend_from_slice(hello);
        (HANDSHAKE, &record[3..5], shared_bin(ctx, &data))
    } else {
        (record[0], &record[1..3], shared_bin(ctx, &record[5..]))
    };
    let small = |n: u8| Promoted::immediate(small_of(n as i64));
    let version = shared_tuple(ctx, &[small(version[0]), small(version[1])]);
    let tag = Promoted::immediate(atom_intern(b"ssl_tls"));
    let nil = Promoted::immediate(NIL);
    shared_tuple(ctx, &[tag, nil, small(content_type), version, data])
}

/// `{ok, Record, Rest}` for the type `ssl_tls`.
fn dp_ssl(ctx: &mut ProcCtx, bin: u64, total: usize) -> u64 {
    let record = bin_bytes(ctx, bin)[..total].to_vec();
    let rest = mana_rt_bin_slice(ctx, bin, total as u64, WHOLE_BINARY as i64);
    // Nothing from here on collects.
    let rest = promote_term(ctx, rest);
    let record = ssl_record(ctx, &record);
    let ok = Promoted::immediate(known().ok);
    shared_tuple(ctx, &[ok, record, rest]).term()
}

fn dp_frame(
    ctx: &mut ProcCtx,
    ty: u64,
    bin: u64,
    len: usize,
    options: &PacketOptions,
    f: Frame,
) -> u64 {
    let (head, body, padding) = match f {
        Frame::More => return dp_more(ctx),
        Frame::Invalid => return dp_invalid(ctx),
        Frame::Known {
            head,
            body,
            padding,
        } => (head, body, padding),
    };
    let total = head + body + padding;
    let too_large = options.packet_size != 0 && body + padding > options.packet_size;
    if too_large || total > i32::MAX as usize {
        return dp_invalid(ctx);
    }
    if total > len {
        return pair_term(ctx, b"more", small_of(total as i64));
    }
    if ty == atom_intern(b"ssl_tls") {
        return dp_ssl(ctx, bin, total);
    }
    // Only these types drop the header.
    let start = if small_int(ty).is_some() { head } else { 0 };
    dp_split(ctx, bin, start..head + body, total)
}

fn dp_whole_line(ctx: &mut ProcCtx, bin: u64, bytes: &[u8], options: &PacketOptions) -> u64 {
    let delimiter = options.line_delimiter.unwrap_or(b'\n');
    let line = bytes.iter().position(|&b| b == delimiter).map(|i| i + 1);
    let seen = line.unwrap_or(bytes.len());
    if options.packet_size != 0 && seen > options.packet_size {
        return dp_invalid(ctx);
    }
    if options.line_length != 0 && seen >= options.line_length {
        return dp_split(ctx, bin, 0..options.line_length, options.line_length);
    }
    match line {
        Some(end) => dp_split(ctx, bin, 0..end, end),
        None => dp_more(ctx),
    }
}

fn dp_invalid(ctx: &mut ProcCtx) -> u64 {
    pair_term(ctx, b"error", atom_intern(b"invalid"))
}

/// `{ok, Packet, Rest}` with those bytes as the packet, and the bytes from `rest`.
fn dp_split(ctx: &mut ProcCtx, bin: u64, packet: std::ops::Range<usize>, rest: usize) -> u64 {
    let mut roots = Roots::new(ctx);
    let bin = roots.push(bin);
    let packet = mana_rt_bin_slice(
        roots.ctx,
        roots.get(bin),
        packet.start as u64,
        packet.len() as i64,
    );
    let packet = roots.push(packet);
    let rest = mana_rt_bin_slice(roots.ctx, roots.get(bin), rest as u64, WHOLE_BINARY as i64);
    let rest = roots.push(rest);
    let t = alloc_nursery(roots.ctx, 4);
    unsafe {
        *t = (3 << 8) | KIND_TUPLE;
        *t.add(1) = atom_intern(b"ok");
        *t.add(2) = roots.get(packet);
        *t.add(3) = roots.get(rest);
    }
    t as u64
}

/// A copy of `t` with lists of bytes in the place of the binaries.
fn with_lists(ctx: &mut ProcCtx, t: u64) -> Promoted {
    if let Some((data, len)) = bin_parts(t) {
        let bytes = unsafe { std::slice::from_raw_parts(data, len) }.to_vec();
        return shared_byte_list(ctx, &bytes);
    }
    match tuple_elems(t) {
        // Nothing here collects, so the elements stay where they are.
        Some(items) => {
            let items: Vec<Promoted> = items.iter().map(|&item| with_lists(ctx, item)).collect();
            shared_tuple(ctx, &items)
        }
        None => Promoted::immediate(t),
    }
}

/// The types `http` and `httph`: `{ok, Packet, Rest}` with the text in lists.
fn packet_with_lists(ctx: &mut ProcCtx, result: u64) -> u64 {
    let Some(&[ok, packet, rest]) = tuple_elems(result) else {
        return result;
    };
    let packet = with_lists(ctx, packet);
    let rest = promote_term(ctx, rest);
    shared_tuple(ctx, &[Promoted::immediate(ok), packet, rest]).term()
}

#[no_mangle]
pub extern "C" fn mana_rt_decode_packet(ctx: *mut ProcCtx, ty: u64, bin: u64, opts: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some((bp, blen)) = bin_parts(bin) else {
        return raise_badarg(ctx);
    };
    let Some(options) = PacketOptions::parse(opts) else {
        return raise_badarg(ctx);
    };
    if options.line_delimiter.is_some() && ty != atom_intern(b"line") {
        return raise_badarg(ctx);
    }
    if let Some(f) = frame(ty, unsafe { std::slice::from_raw_parts(bp, blen) }) {
        return dp_frame(ctx, ty, bin, blen, &options, f);
    }
    if small_int(ty) == Some(0) || ty == atom_intern(b"raw") {
        return match blen {
            0 => dp_more(ctx),
            _ => dp_split(ctx, bin, 0..blen, blen),
        };
    }
    if ty & TAG_MASK != TAG_ATOM {
        return raise_badarg(ctx);
    }
    let bytes = unsafe { std::slice::from_raw_parts(bp, blen) };
    let (header, lists) = match atom_bytes(ty) {
        b"line" => return dp_whole_line(ctx, bin, bytes, &options),
        b"http_bin" => (false, false),
        b"httph_bin" => (true, false),
        b"http" => (false, true),
        b"httph" => (true, true),
        _ => return raise_badarg(ctx),
    };
    let packet = match http_length(bytes, header, &options) {
        Frame::More => return dp_more(ctx),
        Frame::Invalid => return dp_invalid(ctx),
        // A copy, because a collection can move the binary.
        Frame::Known { body, .. } => bytes[..body].to_vec(),
    };
    let saved = ctx.roots_head;
    let mut fr = [0u64, 1, bin];
    fr[0] = saved;
    ctx.roots_head = fr.as_mut_ptr() as u64;
    let slot = &fr[2] as *const u64;
    let r = match header {
        true => dp_httph(ctx, slot, &packet),
        false => dp_http(ctx, slot, &packet),
    };
    ctx.roots_head = saved;
    match lists {
        true => packet_with_lists(ctx, r),
        false => r,
    }
}

/// The length of a request line, a status line, or a header. A header goes on in
/// the next line if that one starts with a blank.
fn http_length(bytes: &[u8], header: bool, options: &PacketOptions) -> Frame {
    let limit = match (options.packet_size, options.line_length) {
        (0, 0) => usize::MAX,
        (0, length) => length,
        (size, _) => size,
    };
    let mut end = 0;
    loop {
        match bytes[end..].iter().position(|&b| b == b'\n') {
            Some(at) => end += at + 1,
            None if bytes.len() >= limit => return Frame::Invalid,
            None => return Frame::More,
        }
        // An empty line ends the headers.
        let folds = header && end > 2;
        match bytes.get(end) {
            Some(next) if folds && is_blank(next) => continue,
            // BEAM does not apply the limit to this input.
            _ if end > limit && bytes != b"\r\n" => return Frame::Invalid,
            None if header && !without_line_end(bytes).is_empty() => return Frame::More,
            _ => return Frame::known(0, end),
        }
    }
}

pub(crate) fn dp_more(ctx: &mut ProcCtx) -> u64 {
    pair_term(ctx, b"more", atom_intern(b"undefined"))
}

pub(crate) fn dp_ok(ctx: &mut ProcCtx, packet: u64, bin_slot: *const u64, rest_at: usize) -> u64 {
    let saved = ctx.roots_head;
    let mut fr = [0u64, 2, NIL, NIL];
    fr[0] = saved;
    fr[2] = packet;
    ctx.roots_head = fr.as_mut_ptr() as u64;
    let r = mana_rt_bin_slice(
        ctx as *mut ProcCtx,
        unsafe { *bin_slot },
        rest_at as u64,
        WHOLE_BINARY as i64,
    );
    let ctx = unsafe { &mut *(ctx as *mut ProcCtx) };
    fr[3] = r;
    let p = alloc_nursery(ctx, 4);
    unsafe {
        *p = (3 << 8) | KIND_TUPLE;
        *p.add(1) = atom_intern(b"ok");
        *p.add(2) = fr[2];
        *p.add(3) = fr[3];
    }
    ctx.roots_head = saved;
    p as u64
}

pub(crate) fn dp_http_error(ctx: &mut ProcCtx, bin_slot: *const u64, packet: &[u8]) -> u64 {
    let lb = bytes_to_new_bin(ctx, packet);
    let err = pair_term(ctx, b"http_error", lb);
    dp_ok(ctx, err, bin_slot, packet.len())
}

/// The packet without the end of its last line.
fn without_line_end(packet: &[u8]) -> &[u8] {
    let line = packet.strip_suffix(b"\n").unwrap_or(packet);
    line.strip_suffix(b"\r").unwrap_or(line)
}

pub(crate) fn dp_http(ctx: &mut ProcCtx, bin_slot: *const u64, packet: &[u8]) -> u64 {
    let line = without_line_end(packet);
    if line.starts_with(b"HTTP/") {
        return dp_response(ctx, bin_slot, packet);
    }
    let Some((method, uri, ver)) = request_line(line) else {
        return dp_http_error(ctx, bin_slot, packet);
    };
    let saved = ctx.roots_head;
    let mut fr = [0u64, 3, NIL, NIL, NIL];
    fr[0] = saved;
    ctx.roots_head = fr.as_mut_ptr() as u64;
    fr[2] = if let Some(name) = HTTP_METHODS.iter().find(|&&m| m.as_bytes() == method) {
        atom_intern(name.as_bytes())
    } else {
        bytes_to_new_bin(ctx, method)
    };
    fr[3] = dp_uri(ctx, uri);
    let vt = alloc_nursery(ctx, 3);
    unsafe {
        *vt = (2 << 8) | KIND_TUPLE;
        *vt.add(1) = small_of(ver.0);
        *vt.add(2) = small_of(ver.1);
    }
    fr[4] = vt as u64;
    let req = alloc_nursery(ctx, 5);
    unsafe {
        *req = (4 << 8) | KIND_TUPLE;
        *req.add(1) = atom_intern(b"http_request");
        *req.add(2) = fr[2];
        *req.add(3) = fr[3];
        *req.add(4) = fr[4];
    }
    ctx.roots_head = saved;
    dp_ok(ctx, req as u64, bin_slot, packet.len())
}

fn is_blank(b: &u8) -> bool {
    matches!(b, b' ' | b'\t')
}

/// The bytes before the first one that `stop` accepts, and the others.
fn split_before(bytes: &[u8], stop: impl Fn(&u8) -> bool) -> (&[u8], &[u8]) {
    bytes.split_at(bytes.iter().position(stop).unwrap_or(bytes.len()))
}

fn skip_blanks(bytes: &[u8]) -> &[u8] {
    split_before(bytes, |b| !is_blank(b)).1
}

/// Splits a method or a header name off. A server that accepts another byte in
/// a header name can disagree with a proxy on where a request ends.
fn split_token(bytes: &[u8]) -> (&[u8], &[u8]) {
    split_before(bytes, |b| {
        // BEAM accepts the byte 127.
        !(b.is_ascii_graphic() || *b == 127) || b"()<>@,;:\\\"/[]?={}".contains(b)
    })
}

fn split_number(bytes: &[u8]) -> Option<(i64, &[u8])> {
    let (digits, rest) = split_before(bytes, |b| !b.is_ascii_digit());
    // BEAM lets a large number wrap.
    let number = digits.iter().fold(0i32, |n, b| {
        n.wrapping_mul(10).wrapping_add((b - b'0') as i32)
    });
    (!digits.is_empty()).then_some((number as i64, rest))
}

fn split_version(line: &[u8]) -> Option<((i64, i64), &[u8])> {
    let (major, rest) = split_number(line.strip_prefix(b"HTTP/")?)?;
    let (minor, rest) = split_number(rest.strip_prefix(b".")?)?;
    Some(((major, minor), rest))
}

/// The method, the URI, and the version.
fn request_line(line: &[u8]) -> Option<(&[u8], &[u8], (i64, i64))> {
    let (method, rest) = split_token(line);
    if method.is_empty() || !rest.first().is_some_and(is_blank) {
        return None;
    }
    let (uri, rest) = split_before(skip_blanks(rest), is_blank);
    if uri.is_empty() {
        return None;
    }
    let version = skip_blanks(rest);
    if version.is_empty() {
        return Some((method, uri, (0, 9)));
    }
    // BEAM ignores what follows the version.
    let (version, _) = split_version(version)?;
    Some((method, uri, version))
}

/// The version, the status, and the reason phrase.
fn status_line(line: &[u8]) -> Option<((i64, i64), i64, &[u8])> {
    let (version, rest) = split_version(line)?;
    if !rest.first().is_some_and(is_blank) {
        return None;
    }
    let rest = skip_blanks(rest);
    if rest.is_empty() {
        return Some((version, 0, rest));
    }
    let (status, rest) = split_number(rest)?;
    (rest.is_empty() || is_blank(&rest[0])).then(|| (version, status, skip_blanks(rest)))
}

pub(crate) fn dp_response(ctx: &mut ProcCtx, bin_slot: *const u64, packet: &[u8]) -> u64 {
    let line = without_line_end(packet);
    let Some((vt, code, phrase)) = status_line(line) else {
        return dp_http_error(ctx, bin_slot, packet);
    };
    let saved = ctx.roots_head;
    let mut fr = [0u64, 2, NIL, NIL];
    fr[0] = saved;
    ctx.roots_head = fr.as_mut_ptr() as u64;
    let vtt = alloc_nursery(ctx, 3);
    unsafe {
        *vtt = (2 << 8) | KIND_TUPLE;
        *vtt.add(1) = small_of(vt.0);
        *vtt.add(2) = small_of(vt.1);
    }
    fr[2] = vtt as u64;
    fr[3] = bytes_to_new_bin(ctx, phrase);
    let resp = alloc_nursery(ctx, 5);
    unsafe {
        *resp = (4 << 8) | KIND_TUPLE;
        *resp.add(1) = atom_intern(b"http_response");
        *resp.add(2) = fr[2];
        *resp.add(3) = small_of(code);
        *resp.add(4) = fr[3];
    }
    ctx.roots_head = saved;
    dp_ok(ctx, resp as u64, bin_slot, packet.len())
}

pub(crate) fn dp_uri(ctx: &mut ProcCtx, uri: &[u8]) -> u64 {
    if uri == b"*" {
        return atom_intern(b"*");
    }
    let lower: Vec<u8> = uri.to_ascii_lowercase();
    for (scheme, name) in [
        (b"http://".as_slice(), &b"http"[..]),
        (b"https://", b"https"),
    ] {
        if lower.starts_with(scheme) {
            let after = &uri[scheme.len()..];
            let path_at = after.iter().position(|&b| b == b'/').unwrap_or(after.len());
            let hostport = &after[..path_at];
            let path: &[u8] = if path_at == after.len() {
                b"/"
            } else {
                &after[path_at..]
            };
            // The address of IPv6 has colons too.
            let address = match hostport.first() {
                Some(b'[') => hostport.iter().position(|&b| b == b']').unwrap_or(0),
                _ => 0,
            };
            let colon = hostport[address..].iter().position(|&b| b == b':');
            let (host, port) = match colon.map(|c| address + c) {
                Some(c) => {
                    let p = std::str::from_utf8(&hostport[c + 1..])
                        .ok()
                        .and_then(|s| s.parse::<i64>().ok());
                    (&hostport[..c], p)
                }
                None => (hostport, None),
            };
            let saved = ctx.roots_head;
            let mut fr = [0u64, 2, NIL, NIL];
            fr[0] = saved;
            ctx.roots_head = fr.as_mut_ptr() as u64;
            fr[2] = bytes_to_new_bin(ctx, host);
            fr[3] = bytes_to_new_bin(ctx, path);
            let t = alloc_nursery(ctx, 6);
            unsafe {
                *t = (5 << 8) | KIND_TUPLE;
                *t.add(1) = atom_intern(b"absoluteURI");
                *t.add(2) = atom_intern(name);
                *t.add(3) = fr[2];
                *t.add(4) = match port {
                    Some(p) => small_of(p),
                    None => atom_intern(b"undefined"),
                };
                *t.add(5) = fr[3];
            }
            ctx.roots_head = saved;
            return t as u64;
        }
    }
    if uri.len() == 1 || uri.starts_with(b"/") {
        let p = bytes_to_new_bin(ctx, uri);
        return pair_term(ctx, b"abs_path", p);
    }
    if let Some(pos) = uri.iter().position(|&b| b == b':') {
        let saved = ctx.roots_head;
        let mut fr = [0u64, 2, NIL, NIL];
        fr[0] = saved;
        ctx.roots_head = fr.as_mut_ptr() as u64;
        fr[2] = bytes_to_new_bin(ctx, &uri[..pos]);
        fr[3] = bytes_to_new_bin(ctx, &uri[pos + 1..]);
        let t = alloc_nursery(ctx, 4);
        unsafe {
            *t = (3 << 8) | KIND_TUPLE;
            *t.add(1) = atom_intern(b"scheme");
            *t.add(2) = fr[2];
            *t.add(3) = fr[3];
        }
        ctx.roots_head = saved;
        return t as u64;
    }
    bytes_to_new_bin(ctx, uri)
}

pub(crate) fn dp_httph(ctx: &mut ProcCtx, bin_slot: *const u64, packet: &[u8]) -> u64 {
    let line = without_line_end(packet);
    if line.is_empty() {
        return dp_ok(ctx, atom_intern(b"http_eoh"), bin_slot, packet.len());
    }
    let (name, value) = split_token(line);
    let Some(value) = value.strip_prefix(b":") else {
        return dp_http_error(ctx, bin_slot, packet);
    };
    // BEAM keeps the line ends inside a folded value.
    let value = skip_blanks(value);
    let canon = canonical_field(name);
    let (idx, field_term_is_atom) = match HTTP_FIELDS
        .iter()
        .position(|&f| f.as_bytes() == canon.as_slice())
    {
        Some(i) => (i as i64 + 1, true),
        None => (0, false),
    };
    let saved = ctx.roots_head;
    let mut fr = [0u64, 2, NIL, NIL];
    fr[0] = saved;
    ctx.roots_head = fr.as_mut_ptr() as u64;
    fr[2] = if field_term_is_atom {
        atom_intern(HTTP_FIELDS[(idx - 1) as usize].as_bytes())
    } else {
        bytes_to_new_bin(ctx, &canon)
    };
    fr[3] = bytes_to_new_bin(ctx, value);
    let orig = bytes_to_new_bin(ctx, name);
    let mut fr2 = [0u64, 1, orig];
    fr2[0] = ctx.roots_head;
    ctx.roots_head = fr2.as_mut_ptr() as u64;
    let h = alloc_nursery(ctx, 6);
    unsafe {
        *h = (5 << 8) | KIND_TUPLE;
        *h.add(1) = atom_intern(b"http_header");
        *h.add(2) = small_of(idx);
        *h.add(3) = fr[2];
        *h.add(4) = fr2[2];
        *h.add(5) = fr[3];
    }
    ctx.roots_head = saved;
    dp_ok(ctx, h as u64, bin_slot, packet.len())
}
