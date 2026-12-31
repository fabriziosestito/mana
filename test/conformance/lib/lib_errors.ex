defmodule Conf.LibErrors do
  @moduledoc """
  The errors of :zlib and :gen_tcp, MD5, and :binary.encode_unsigned of large
  integers.
  """

  def go do
    zlib()
    streams()
    encode_unsigned()
    md5()
    connect()
  end

  defp try_it(name, f) do
    result =
      try do
        inspect(f.(), limit: 30)
      rescue
        e in ArgumentError -> inspect(e.__struct__)
        e -> inspect(e)
      catch
        kind, reason -> inspect({kind, reason})
      end

    IO.puts("#{name}: #{result}")
  end

  defp cut(bin), do: binary_part(bin, 0, byte_size(bin) - 3)

  defp flip(bin) do
    size = byte_size(bin) - 2
    <<head::binary-size(^size), byte, rest::binary>> = bin
    <<head::binary, Bitwise.bxor(byte, 1), rest::binary>>
  end

  defp zlib do
    text = "hello hello hello"

    for {name, inflate, data} <- [
          {"uncompress", &:zlib.uncompress/1, :zlib.compress(text)},
          {"gunzip", &:zlib.gunzip/1, :zlib.gzip(text)},
          {"unzip", &:zlib.unzip/1, :zlib.zip(text)}
        ] do
      try_it(name <> " ok", fn -> inflate.(data) end)
      try_it(name <> " garbage", fn -> inflate.("not compressed") end)
      try_it(name <> " empty", fn -> inflate.("") end)
      try_it(name <> " cut", fn -> inflate.(cut(data)) end)
      try_it(name <> " trailing", fn -> inflate.(data <> "trailing") end)
      try_it(name <> " twice", fn -> inflate.(data <> data) end)
      try_it(name <> " no iodata", fn -> inflate.(:x) end)
    end

    try_it("uncompress checksum", fn -> :zlib.uncompress(flip(:zlib.compress(text))) end)
    try_it("gunzip size", fn -> :zlib.gunzip(flip(:zlib.gzip(text))) end)
    <<_::binary-size(10), rest::binary>> = :zlib.gzip(text)
    named = <<31, 139, 8, 8, 0, 0, 0, 0, 0, 3, "name", 0>> <> rest
    try_it("gunzip name", fn -> :zlib.gunzip(named) end)
  end

  defp streams do
    good = :zlib.compress("hello hello hello")

    for {name, data} <- [
          ok: good,
          garbage: "not compressed at all",
          checksum: flip(good),
          trailing: good <> "tt"
        ] do
      z = :zlib.open()
      :zlib.inflateInit(z)
      try_it("#{name}", fn -> :zlib.safeInflate(z, data) end)
      try_it("#{name} again", fn -> :zlib.safeInflate(z, "") end)
      try_it("#{name} end", fn -> :zlib.inflateEnd(z) end)
    end

    z = :zlib.open()
    try_it("not initialized", fn -> :zlib.safeInflate(z, "x") end)
    try_it("end not initialized", fn -> :zlib.inflateEnd(z) end)
    :zlib.inflateInit(z)
    try_it("end too early", fn -> :zlib.inflateEnd(z) end)
    try_it("reset", fn -> reset(good) end)
  end

  defp reset(good) do
    z = :zlib.open()
    :zlib.inflateInit(z)

    try do
      :zlib.safeInflate(z, "garbage")
    rescue
      _ -> :ok
    end

    :zlib.inflateReset(z)
    :zlib.safeInflate(z, good)
  end

  defp encode_unsigned do
    for n <- [0, 1, 255, 256, 2 ** 60 - 1, 2 ** 60, 2 ** 64, 2 ** 100 + 5, -1, -(2 ** 70), 1.5] do
      try_it("encode #{n}", fn -> :binary.encode_unsigned(n) end)
      try_it("little #{n}", fn -> :binary.encode_unsigned(n, :little) end)
    end

    try_it("endian", fn -> :binary.encode_unsigned(1, :middle) end)
    try_it("endian", fn -> :binary.decode_unsigned("a", :middle) end)
    n = 3 ** 500
    IO.inspect(:binary.decode_unsigned(:binary.encode_unsigned(n)) == n)
  end

  defp md5 do
    IO.inspect(Base.encode16(:erlang.md5("abc")))
    IO.inspect(:erlang.md5(["a", ?b, ["c"]]) == :crypto.hash(:md5, "abc"))
    IO.inspect(Base.encode16(:crypto.mac(:hmac, :md5, "key", "data")))
    try_it("md5", fn -> :erlang.md5(:x) end)
  end

  defp connect do
    # The .invalid domain never resolves.
    host = ~c"no-such-host.invalid"
    try_it("unknown", fn -> :gen_tcp.connect(host, 80, []) end)
    try_it("unknown atom", fn -> :gen_tcp.connect(List.to_atom(host), 80, [], 20_000) end)
    try_it("bad address", fn -> :gen_tcp.connect({1, 2, 3}, 80, []) end)
    try_it("refused", fn -> :gen_tcp.connect(~c"localhost", 1, []) end)
    # The others run during the lookup, and the messages stay.
    send(self(), :before)
    task = Task.async(fn -> :gen_tcp.connect(host, 80, []) end)
    IO.inspect(:gen_tcp.connect(host, 80, []))
    IO.inspect(Task.await(task))
    IO.inspect(receive do: (m -> m))
  end
end
