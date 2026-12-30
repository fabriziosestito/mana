defmodule Conf.BinaryAppend do
  @moduledoc """
  Appends to a binary, which can share the free space of a buffer.
  """

  def go do
    text = Enum.reduce(1..100_000, "", fn i, acc -> acc <> Integer.to_string(i) end)
    IO.inspect({byte_size(text), :erlang.phash2(text)})

    base = grow(:binary.copy("b", 300), 5)
    IO.inspect(ends(for i <- 1..6, do: <<base::binary, i>>))
    a = <<base::binary, "first">>
    b = <<base::binary, "second">>
    c = <<a::binary, "third">>
    d = <<a::binary, a::binary, b::binary, 1::32, 0x20AC::utf8>>
    IO.inspect(ends([base, a, b, c, d]))

    tail = binary_part(c, 100, byte_size(c) - 100)
    IO.inspect(ends([<<tail::binary, "x">>, <<c::binary, "y">>, <<tail::binary, "z">>]))
    middle = binary_part(c, 100, 200)
    IO.inspect(ends([<<middle::binary, "x">>, c]))

    IO.inspect(
      try do
        <<c::binary, 1, hd([:not_binary])::binary>>
      rescue
        ArgumentError -> :badarg
      end
    )

    IO.inspect(ends([<<c::binary, 9>>, c]))
    IO.inspect(shared(grow(base, 50)))
    IO.inspect(stored(base))
    IO.inspect(interleaved(2_000, "", ""))
    IO.inspect(<<base::binary, "k">> == <<base::binary, "k">>)
    IO.inspect(%{<<base::binary, "k">> => 1}[<<base::binary, "k">>])
  end

  defp grow(bin, 0), do: bin
  defp grow(bin, n), do: grow(<<bin::binary, n>>, n - 1)

  defp ends(bins) do
    for bin <- bins do
      size = byte_size(bin)
      {size, :erlang.phash2(bin), binary_part(bin, size, -min(size, 12))}
    end
  end

  # Every process appends to the same binary.
  defp shared(bin) do
    parent = self()

    pids =
      for n <- 1..20 do
        spawn_link(fn -> send(parent, {self(), :erlang.phash2(fill(bin, n, 200))}) end)
      end

    for pid <- pids do
      receive do
        {^pid, hash} -> hash
      end
    end
  end

  defp fill(bin, _, 0), do: bin

  defp fill(bin, n, left) do
    if rem(left, 50) == 0, do: :erlang.yield()
    fill(<<bin::binary, n>>, n, left - 1)
  end

  defp stored(bin) do
    table = :ets.new(:t, [])
    :ets.insert(table, {:k, <<bin::binary, "row">>})
    [{:k, row}] = :ets.lookup(table, :k)
    ends([<<row::binary, "1">>, <<row::binary, "2">>, row])
  end

  defp interleaved(0, a, b), do: ends([a, b])
  defp interleaved(n, a, b), do: interleaved(n - 1, a <> "a", b <> <<n::16>> <> "b")
end
