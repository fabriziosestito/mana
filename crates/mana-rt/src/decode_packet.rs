use std::ops::Range;

use super::heap::{Arg, Ctx, Heap, Ret, Root, Term};

/// The known-header table of erts. Each entry holds the atom text. The
/// position of an entry gives the index in the second element of the
/// http_header tuple.
const HTTP_FIELDS: &[&str] = &[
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

const HTTP_METHODS: &[&str] = &["OPTIONS", "GET", "HEAD", "POST", "PUT", "DELETE", "TRACE"];

fn canonical_field(name: &[u8]) -> Vec<u8> {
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

#[derive(Default)]
struct PacketOptions {
    /// The largest body, or 0 for no limit.
    packet_size: usize,
    /// A longer line is cut, unless this is 0.
    line_length: usize,
    line_delimiter: Option<u8>,
}

impl PacketOptions {
    fn parse(opts: Term) -> Option<PacketOptions> {
        let mut options = PacketOptions::default();
        for option in opts.as_list()? {
            let (name, value) = option.as_option()?;
            let value = value.as_small()?;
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
fn frame(ty: Term, bytes: &[u8]) -> Option<Frame> {
    let sized = |head: usize, body: &dyn Fn() -> Option<usize>| match bytes.len() >= head {
        false => Frame::More,
        true => body().map_or(Frame::Invalid, |body| Frame::known(head, body)),
    };
    if let Some(head @ (1 | 2 | 4)) = ty.as_size() {
        return Some(sized(head, &|| Some(big_endian(&bytes[..head]))));
    }
    Some(match ty.as_atom()? {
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
fn ssl_record(heap: &mut Heap, record: &[u8]) -> Root {
    const HANDSHAKE: u8 = 22;
    const CLIENT_HELLO: u8 = 1;
    let (content_type, version, data) = if is_ssl2_hello(record) {
        let hello = &record[3..];
        let mut data = (hello.len() as u32).to_be_bytes().to_vec();
        data[0] = CLIENT_HELLO;
        data.extend_from_slice(hello);
        (HANDSHAKE, &record[3..5], heap.binary(&data))
    } else {
        (record[0], &record[1..3], heap.binary(&record[5..]))
    };
    let small = |n: u8| Term::size(n as usize).into();
    let version = heap.tuple(&[small(version[0]), small(version[1])]);
    heap.tuple(&[
        Term::atom(b"ssl_tls").into(),
        Term::NIL.into(),
        small(content_type),
        version.into(),
        data.into(),
    ])
}

/// `{ok, Packet, Rest}` with the bytes from `rest_at` as the rest.
fn dp_ok(heap: &mut Heap, packet: Root, bin: Root, rest_at: usize) -> Root {
    let len = heap.get(bin).as_bytes().map_or(0, <[u8]>::len);
    let rest = heap.slice(bin, rest_at..len);
    heap.tuple(&[Term::atom(b"ok").into(), packet.into(), rest.into()])
}

/// `{ok, Record, Rest}` for the type `ssl_tls`.
fn dp_ssl(heap: &mut Heap, bin: Root, total: usize) -> Root {
    let record = heap.get(bin).as_bytes().expect("a binary")[..total].to_vec();
    let record = ssl_record(heap, &record);
    dp_ok(heap, record, bin, total)
}

fn dp_frame(heap: &mut Heap, ty: Root, bin: Root, options: &PacketOptions, f: Frame) -> Root {
    let (head, body, padding) = match f {
        Frame::More => return dp_more(heap),
        Frame::Invalid => return dp_invalid(heap),
        Frame::Known {
            head,
            body,
            padding,
        } => (head, body, padding),
    };
    let total = head + body + padding;
    let too_large = options.packet_size != 0 && body + padding > options.packet_size;
    if too_large || total > i32::MAX as usize {
        return dp_invalid(heap);
    }
    if total > heap.get(bin).as_bytes().map_or(0, <[u8]>::len) {
        return heap.tuple(&[Term::atom(b"more").into(), Term::size(total).into()]);
    }
    if heap.get(ty).as_atom() == Some(b"ssl_tls") {
        return dp_ssl(heap, bin, total);
    }
    // Only these types drop the header.
    let has_size = heap.get(ty).as_small().is_some();
    let start = if has_size { head } else { 0 };
    dp_split(heap, bin, start..head + body, total)
}

/// The length of the line with its end. A line that is too long is cut.
fn line_length(bytes: &[u8], options: &PacketOptions) -> Frame {
    let delimiter = options.line_delimiter.unwrap_or(b'\n');
    let line = bytes.iter().position(|&b| b == delimiter).map(|i| i + 1);
    let seen = line.unwrap_or(bytes.len());
    if options.packet_size != 0 && seen > options.packet_size {
        return Frame::Invalid;
    }
    if options.line_length != 0 && seen >= options.line_length {
        return Frame::known(0, options.line_length);
    }
    line.map_or(Frame::More, |end| Frame::known(0, end))
}

fn dp_invalid(heap: &mut Heap) -> Root {
    heap.tuple(&[Term::atom(b"error").into(), Term::atom(b"invalid").into()])
}

fn dp_more(heap: &mut Heap) -> Root {
    heap.tuple(&[Term::atom(b"more").into(), Term::atom(b"undefined").into()])
}

/// `{ok, Packet, Rest}` with those bytes as the packet, and the bytes from `rest_at`.
fn dp_split(heap: &mut Heap, bin: Root, packet: Range<usize>, rest_at: usize) -> Root {
    let packet = heap.slice(bin, packet);
    dp_ok(heap, packet, bin, rest_at)
}

/// A copy of `t` with lists of bytes in the place of the binaries.
fn with_lists(heap: &mut Heap, t: Root) -> Root {
    if let Some(bytes) = heap.get(t).as_bytes() {
        let bytes = bytes.to_vec();
        return heap.byte_list(&bytes);
    }
    let Some(arity) = heap.get(t).as_tuple().map(<[Term]>::len) else {
        return t;
    };
    let fields = heap.mark();
    for i in 0..arity {
        let field = heap.root(heap.get(t).as_tuple().expect("a tuple")[i]);
        let copy = with_lists(heap, field);
        heap.keep(fields.after(i), heap.get(copy));
    }
    heap.tuple_from(fields)
}

#[no_mangle]
pub extern "C" fn mana_rt_decode_packet(ctx: Ctx, ty: Arg, bin: Arg, opts: Arg) -> Ret {
    let (mut heap, [ty, bin, opts]) = Heap::enter(ctx, [ty, bin, opts]);
    match decode_packet(&mut heap, ty, bin, opts) {
        Some(result) => heap.ret(result),
        None => heap.badarg(),
    }
}

/// None is a badarg.
fn decode_packet(heap: &mut Heap, ty: Root, bin: Root, opts: Root) -> Option<Root> {
    let bytes = heap.get(bin).as_bytes()?;
    let options = PacketOptions::parse(heap.get(opts))?;
    let kind = heap.get(ty);
    if options.line_delimiter.is_some() && kind.as_atom() != Some(b"line") {
        return None;
    }
    if let Some(f) = frame(kind, bytes) {
        return Some(dp_frame(heap, ty, bin, &options, f));
    }
    if kind.as_small() == Some(0) || kind.as_atom() == Some(b"raw") {
        return Some(match bytes.len() {
            0 => dp_more(heap),
            len => dp_split(heap, bin, 0..len, len),
        });
    }
    let (header, lists) = match kind.as_atom()? {
        b"line" => {
            return Some(match line_length(bytes, &options) {
                Frame::More => dp_more(heap),
                Frame::Invalid => dp_invalid(heap),
                Frame::Known { body, .. } => dp_split(heap, bin, 0..body, body),
            })
        }
        b"http_bin" => (false, false),
        b"httph_bin" => (true, false),
        b"http" => (false, true),
        b"httph" => (true, true),
        _ => return None,
    };
    let text = match http_length(bytes, header, &options) {
        Frame::More => return Some(dp_more(heap)),
        Frame::Invalid => return Some(dp_invalid(heap)),
        // A copy, because a collection can move the binary.
        Frame::Known { body, .. } => bytes[..body].to_vec(),
    };
    let packet = match header {
        true => dp_httph(heap, &text),
        false => dp_http(heap, &text),
    };
    let packet = match packet {
        Some(packet) => packet,
        None => {
            let text = heap.binary(&text);
            heap.tuple(&[Term::atom(b"http_error").into(), text.into()])
        }
    };
    let packet = if lists {
        with_lists(heap, packet)
    } else {
        packet
    };
    Some(dp_ok(heap, packet, bin, text.len()))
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

/// The packet without the end of its last line.
fn without_line_end(packet: &[u8]) -> &[u8] {
    let line = packet.strip_suffix(b"\n").unwrap_or(packet);
    line.strip_suffix(b"\r").unwrap_or(line)
}

/// None is a line that is not valid.
fn dp_http(heap: &mut Heap, packet: &[u8]) -> Option<Root> {
    let line = without_line_end(packet);
    if line.starts_with(b"HTTP/") {
        return dp_response(heap, line);
    }
    let (method, uri, version) = request_line(line)?;
    let method = match HTTP_METHODS.iter().find(|m| m.as_bytes() == method) {
        Some(name) => Term::atom(name.as_bytes()).into(),
        None => heap.binary(method).into(),
    };
    let uri = dp_uri(heap, uri);
    let version = dp_version(heap, version);
    let tag = Term::atom(b"http_request").into();
    Some(heap.tuple(&[tag, method, uri.into(), version.into()]))
}

fn dp_version(heap: &mut Heap, (major, minor): (i64, i64)) -> Root {
    heap.tuple(&[Term::small(major).into(), Term::small(minor).into()])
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

fn dp_response(heap: &mut Heap, line: &[u8]) -> Option<Root> {
    let (version, code, phrase) = status_line(line)?;
    let version = dp_version(heap, version);
    let phrase = heap.binary(phrase);
    Some(heap.tuple(&[
        Term::atom(b"http_response").into(),
        version.into(),
        Term::small(code).into(),
        phrase.into(),
    ]))
}

fn dp_uri(heap: &mut Heap, uri: &[u8]) -> Root {
    if uri == b"*" {
        return heap.root(Term::atom(b"*"));
    }
    let lower: Vec<u8> = uri.to_ascii_lowercase();
    for (scheme, name) in [
        (b"http://".as_slice(), &b"http"[..]),
        (b"https://", b"https"),
    ] {
        if lower.starts_with(scheme) {
            return dp_absolute_uri(heap, name, &uri[scheme.len()..]);
        }
    }
    if uri.len() == 1 || uri.starts_with(b"/") {
        let path = heap.binary(uri);
        return heap.tuple(&[Term::atom(b"abs_path").into(), path.into()]);
    }
    if let Some(pos) = uri.iter().position(|&b| b == b':') {
        let scheme = heap.binary(&uri[..pos]);
        let rest = heap.binary(&uri[pos + 1..]);
        return heap.tuple(&[Term::atom(b"scheme").into(), scheme.into(), rest.into()]);
    }
    heap.binary(uri)
}

/// The port of a URI, or None for 0 and for text that is not a number. BEAM keeps
/// the low 32 bits of a larger number.
fn uri_port(digits: &[u8]) -> Option<i64> {
    let mut port = 0i32;
    for digit in digits {
        if !digit.is_ascii_digit() {
            return None;
        }
        port = port.wrapping_mul(10).wrapping_add((digit - b'0') as i32);
    }
    (port != 0).then_some(port as i64)
}

/// `{absoluteURI, Scheme, Host, Port, Path}` from the URI after `scheme://`.
fn dp_absolute_uri(heap: &mut Heap, scheme: &[u8], after: &[u8]) -> Root {
    let path_at = after.iter().position(|&b| b == b'/').unwrap_or(after.len());
    let hostport = &after[..path_at];
    let path: &[u8] = if path_at == after.len() {
        b"/"
    } else {
        &after[path_at..]
    };
    // The address of IPv6 has colons too. BEAM ignores other text after it, but
    // without a colon, all of the text is the host.
    let find = |wanted: u8| hostport.iter().position(|&b| b == wanted);
    let host_end = match (find(b':'), find(b']')) {
        (Some(_), Some(bracket)) if hostport[0] == b'[' => bracket + 1,
        (Some(colon), _) => colon,
        (None, _) => hostport.len(),
    };
    let (host, rest) = hostport.split_at(host_end);
    let port = rest.strip_prefix(b":").and_then(uri_port);
    let host = heap.binary(host);
    let path = heap.binary(path);
    let port = port.map_or_else(|| Term::atom(b"undefined"), Term::small);
    heap.tuple(&[
        Term::atom(b"absoluteURI").into(),
        Term::atom(scheme).into(),
        host.into(),
        port.into(),
        path.into(),
    ])
}

/// None is a line that is not valid.
fn dp_httph(heap: &mut Heap, packet: &[u8]) -> Option<Root> {
    let line = without_line_end(packet);
    if line.is_empty() {
        return Some(heap.root(Term::atom(b"http_eoh")));
    }
    let (name, value) = split_token(line);
    // BEAM keeps the line ends inside a folded value.
    let value = skip_blanks(value.strip_prefix(b":")?);
    let canon = canonical_field(name);
    let known = HTTP_FIELDS
        .iter()
        .position(|f| f.as_bytes() == canon.as_slice());
    let (index, field) = match known {
        Some(i) => (i + 1, Term::atom(HTTP_FIELDS[i].as_bytes()).into()),
        None => (0, heap.binary(&canon).into()),
    };
    let value = heap.binary(value);
    let original = heap.binary(name);
    Some(heap.tuple(&[
        Term::atom(b"http_header").into(),
        Term::size(index).into(),
        field,
        original.into(),
        value.into(),
    ]))
}
