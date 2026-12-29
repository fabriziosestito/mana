defmodule Conf.LibErrors do
  @moduledoc """
  The errors of :zlib and :gen_tcp, MD5, and :binary.encode_unsigned of large
  integers.
  """

  def go do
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
