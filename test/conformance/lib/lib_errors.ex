defmodule Conf.LibErrors do
  @moduledoc """
  The errors of :zlib and :gen_tcp, MD5, and :binary.encode_unsigned of large
  integers.
  """

  def go do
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
