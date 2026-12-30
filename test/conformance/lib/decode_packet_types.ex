defmodule Conf.DecodePacketTypes do
  @moduledoc """
  The packet types of `:erlang.decode_packet/3` and its options.
  """

  def go do
    t = &show/3

    for ty <- [:raw, 0, 1, 2, 4],
        b <- [
          "",
          <<0>>,
          <<0, 2, "abc">>,
          <<0, 0, 0, 1, "xy">>,
          <<3, "abcdef">>,
          <<0, 0>>,
          <<255, 255, 255, 255, 1>>,
          <<0, 0, 0>>
        ],
        do: t.(ty, b, [])

    for b <- ["", "ab", "ab\ncd", "\n", "abcdef\ngh"],
        o <- [
          [],
          [line_length: 3],
          [packet_size: 3],
          [line_delimiter: ?c],
          [packet_size: 6],
          [line_length: 2, packet_size: 4]
        ],
        do: t.(:line, b, o)

    for ty <- [1, 2, 4, :raw],
        o <- [
          [packet_size: 2],
          [packet_size: 3],
          [packet_size: 0],
          [foo: 1],
          :x,
          [packet_size: -1],
          [packet_size: :a],
          [line_delimiter: 300]
        ],
        do: t.(ty, <<0, 0, 0, 5, "abcdefgh">>, o)

    for b <- [
          <<3, 0, 0, 6, "abc">>,
          <<3, 0, 0, 4>>,
          <<3, 0, 0, 3, 1>>,
          <<2, 0, 0, 6, "abc">>,
          <<3, 0>>,
          <<3, 0, 0, 10, 1>>,
          <<2>>
        ],
        do: t.(:tpkt, b, [])

    for b <- [
          <<48, 3, "abcde">>,
          <<48, 3, "a">>,
          <<48>>,
          "",
          <<48, 0x81, 3, "abcd">>,
          <<48, 0x82, 0>>,
          <<48, 0x80, 1>>,
          <<48, 0x85, 0, 0, 0, 0, 1, "ab">>,
          <<48, 0x84, 255, 255, 255, 255, 1>>,
          <<0x1F, 0x81, 0x01, 2, "abc">>,
          <<0x1F, 0x81>>,
          <<0x3F, 1, 1, "zz">>
        ],
        do: t.(:asn1, b, [])

    for b <- [
          <<1, 2, 0, 1, 0, 3, 2, 0, "abcde", "Q">>,
          <<1, 2, 0, 1, 0, 3, 2, 0, "ab">>,
          <<1, 2, 3>>,
          <<2, 2, 0, 1, 0, 3, 2, 0, "abcde">>,
          <<2>>
        ],
        do: t.(:fcgi, b, [])

    for b <- [<<0x80, 0, 0, 2, "abc">>, <<0, 0, 0, 5, "a">>, <<0, 0, 0>>, <<0, 0, 0, 0, 1>>],
        do: t.(:sunrm, b, [])

    for b <- [
          <<"GIOP", 1, 0, 0, 0, 0, 0, 0, 2, "abc">>,
          <<"GIOP", 1, 0, 1, 0, 2, 0, 0, 0, "abc">>,
          <<"GIO">>,
          <<"GIOX", 1, 0, 0, 0, 0, 0, 0, 2, "abc">>,
          <<"GIOP", 1, 0, 0, 0, 0, 0, 0, 9, "abc">>
        ],
        do: t.(:cdr, b, [])

    ssl_tls()

    for ty <- [:http, :http_bin, :httph, :httph_bin],
        b <- [
          "GET /a HTTP/1.1\r\nx",
          "GET http://h:80/p?q HTTP/1.0\r\n",
          "FOO * HTTP/1.1\r\n",
          "bad\r\n",
          "HTTP/1.1 200 OK\r\n",
          "Host: a\r\nb",
          "X-y: z\r\n\r\n",
          "\r\nrest",
          "GE",
          "CONNECT h:443 HTTP/1.1\r\n",
          "GET sch:rest HTTP/1.1\r\n"
        ],
        do: t.(ty, b, [])

    for ty <- [:foo, 3, 8, "x", nil, :https], do: t.(ty, "abc", [])
    t.(:line, ~c"abc", [])
    lines()
    limits()
  end

  defp ssl_tls do
    long = String.duplicate("x", 300)

    for b <- [
          "",
          <<22, 3, 1, 0>>,
          <<22, 3, 1, 0, 3>>,
          <<22, 3, 1, 0, 3, "ab">>,
          <<22, 3, 3, 0, 3, "abc">>,
          <<23, 3, 3, 0, 3, "abcde">>,
          <<23, 3, 3, 1, 44, long::binary, long::binary>>,
          <<21, 3, 0, 0, 0>>,
          <<0, 0, 0, 0, 1, 9, 9>>,
          <<255, 3, 1, 255, 255, 1>>,
          # The client hello of SSL 2.
          <<0x80, 46, 1, 3>>,
          <<0x80, 46, 1, 3, 1, "abc">>,
          <<0x80, 5, 1, 3, 1, "abcdef">>,
          <<0x80, 9, 1, 0, 2, "abcdef">>,
          <<0x81, 47, 1, 3, 1, long::binary, "rest">>,
          <<0x80, 3, 1, 3, 1, 7>>,
          <<0x80, 2, 1, 3, 1, 7>>,
          <<0x80, 0, 1, 3, 1, 7>>,
          <<0xFF, 0xFF, 1, 3, 1, 7>>,
          # The first bit without the type of a client hello.
          <<0x80, 46, 2, 0, 1, "ab">>
        ],
        o <- [
          [],
          [packet_size: 0],
          [packet_size: 2],
          [packet_size: 3],
          [packet_size: 6],
          [line_length: 2]
        ],
        do: show(:ssl_tls, b, o)

    show(:ssl_tls, <<22, 3, 1, 0, 1, 5>>, line_delimiter: ?a)
    show(:ssl_tls, ~c"abcdef", [])
  end

  defp limits do
    for n <- 1..3, ty <- [:http, :http_bin, :httph, :httph_bin], b <- ["\r\n", "\r\na", "\n"] do
      show(ty, b, packet_size: n)
      show(ty, b, line_length: n)
    end

    for ty <- [:http_bin, :httph_bin],
        b <- [
          "ab",
          "abcd",
          "abcde",
          "abc:def:",
          "a: b\r\nX",
          "ab: c\r\nX",
          "a: b\r\n",
          "GET / HTTP/1.1\r\n",
          "\r\n",
          "\r\nX",
          "a: b\r\n c\r\nX",
          "a: b\r\n c\r\n",
          "42\r\n Host\r\nX",
          "42\r\n Host",
          "42\r\nX",
          "42\r\n",
          "\r\n X\r\nY",
          "\n",
          "\n X",
          "a\n b\nX"
        ],
        o <- [
          [],
          [line_length: 4],
          [packet_size: 4],
          [packet_size: 5],
          [packet_size: 6],
          [packet_size: 14],
          [line_length: 6]
        ],
        do: show(ty, b, o)

    for b <- [
          <<127, "etag: a\r\nX">>,
          <<"a", 127, "b: a\r\nX">>,
          <<"a", 1, "b: a\r\nX">>,
          <<"a", 128, "b: a\r\nX">>
        ],
        do: show(:httph_bin, b, [])

    for b <- [
          <<127, "a / HTTP/1.1\r\n">>,
          "GET / HTTP/1.1POST\r\n",
          "GET / HTTP/1.1 x\r\n",
          "GET / HTTP/1.x\r\n",
          "GET / HTTP/1.\r\n",
          "GET / HTTP/.1\r\n",
          "GET / HTTP/99999999999.1\r\n",
          "HTTP/1.1x 200 OK\r\n",
          "HTTP/1.1 99999999999 OK\r\n",
          "HTTP/1.1  \r\n",
          "HTTP/ 200 OK\r\n",
          "HTTP/a b\r\n",
          "HTTPS / HTTP/1.1\r\n",
          "HTTP / HTTP/1.1\r\n"
        ],
        do: show(:http_bin, b, [])

    for b <- [
          <<1, 133>>,
          <<1, 133, 0, 0, 0, 0>>,
          <<1, 133, 0, 0, 0, 0, 0>>,
          <<1, 133, 0, 0, 0, 0, 0, 0>>,
          <<1, 255>>,
          <<1, 132, 0, 0>>
        ],
        do: show(:asn1, b, [])

    for ty <- [
          :raw,
          0,
          1,
          2,
          4,
          :line,
          :http,
          :httph,
          :http_bin,
          :asn1,
          :tpkt,
          :fcgi,
          :cdr,
          :sunrm,
          :foo
        ],
        do: show(ty, "ab\ncdefg", line_delimiter: ?c)

    for n <- [19, 20, 21, 22, 49, 50, 51, 52],
        do: show(:httph_bin, String.duplicate("a", n - 2) <> "-b: 1\r\nX", [])

    for ty <- [:http_bin, :httph_bin],
        b <- ["a\n", "ab\n", "a\n\n", "a: b\n c"],
        do: show(ty, b, [])
  end

  defp lines do
    for l <- [
          "GET /",
          "GET  /a  HTTP/1.1",
          "GET /a b HTTP/1.1",
          "GET /a HTTP/1.1 ",
          "GET",
          "GET ",
          "G(T / HTTP/1.1",
          "GET / HTTP/x",
          "GET / HTTP/1",
          "GET / HTTP/12.34",
          "GET / HTTPX/1.1",
          "GET / FOO",
          " GET / HTTP/1.1",
          "GET\t/\tHTTP/1.1",
          "get / HTTP/1.1",
          "GET : HTTP/1.1",
          "GET a: HTTP/1.1",
          "GET :b HTTP/1.1",
          "GET a:b:c HTTP/1.1",
          "GET rel HTTP/1.1",
          "GET *x HTTP/1.1",
          "GET http:x HTTP/1.1",
          "GET http:// HTTP/1.1",
          "GET http://[::1]:80/a HTTP/1.1",
          "GET http://[::1]/a HTTP/1.1",
          "GET http://h:ab/a HTTP/1.1",
          "GET HTTP://H/a HTTP/1.1",
          "GET https://h:/a HTTP/1.1",
          "HTTP/1.1 200",
          "HTTP/1.1 200 ",
          "HTTP/1.1  200  OK  x ",
          "HTTP/1.1 2x0 OK",
          "HTTP/1.1",
          "HTTP/1.x 200 OK",
          "HTTP/1.1 0 no",
          "LONGMETHODNAMELONGMETHODNAME / HTTP/1.1",
          "a@b / HTTP/1.1",
          "OPTIONS / HTTP/0.9",
          "TRACE / HTTP/1.1",
          "PATCH / HTTP/1.1",
          "GET http://h?x HTTP/1.1",
          "GET http://u@h:1/ HTTP/1.1",
          "",
          "é / HTTP/1.1"
        ],
        do:
          (
            show(:http_bin, l <> "\r\n", [])
            show(:http_bin, l <> "\n", [])
          )

    for l <- [
          "A:b",
          "A : b",
          "A b: c",
          ": x",
          "A:",
          "A: ",
          "A:\t b \t",
          "Host : x",
          "aB-cD-e: 1",
          "A(b: c",
          "x_y: 1",
          "ab--cd: 1",
          "-a: 1",
          "averyveryveryverylongheadername-x: 1",
          "host: é"
        ],
        do:
          (
            show(:httph_bin, l <> "\r\nX", [])
            show(:httph, l <> "\nX", [])
          )
  end

  defp show(type, bin, options) do
    result =
      try do
        :erlang.decode_packet(type, bin, options)
      rescue
        e -> e.__struct__
      end

    IO.puts(inspect({type, bin, options}) <> " => " <> inspect(result, limit: :infinity))
  end
end
