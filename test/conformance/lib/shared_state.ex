defmodule Conf.SharedState do
  @moduledoc ":counters, :atomics and :persistent_term."

  @max 2 ** 63 - 1
  @min -(2 ** 63)

  def go do
    counters()
    atomics()
    processes()
    terms()
  end

  defp counters do
    for opts <- [[], [:atomics], [:write_concurrency]] do
      c = :counters.new(3, opts)
      :counters.add(c, 1, 5)
      :counters.sub(c, 1, 2)
      :counters.put(c, 2, -9)
      :counters.put(c, 3, @max)
      :counters.add(c, 3, 1)
      show(for i <- 1..3, do: :counters.get(c, i))
      show(:counters.info(c).size)
    end

    c = :counters.new(1, [])

    for f <- [
          fn -> :counters.get(c, id(2)) end,
          fn -> :counters.get(c, id(0)) end,
          fn -> :counters.new(id(0), []) end,
          fn -> :counters.new(1, [:zork]) end,
          fn -> :counters.add(c, 1, id(:a)) end,
          fn -> :counters.put(c, 1, id(2 ** 64)) end,
          fn -> :counters.get(id(1), 1) end
        ],
        do: show(catching(f))
  end

  defp atomics do
    a = :atomics.new(2, [])
    show(:atomics.put(a, 1, 5))
    show(:atomics.add_get(a, 1, 3))
    show(:atomics.sub_get(a, 1, 10))
    show({:atomics.add(a, 1, 1), :atomics.sub(a, 1, 2), :atomics.get(a, 1)})
    show(:atomics.exchange(a, 1, 7))
    show(:atomics.compare_exchange(a, 1, 7, 8))
    show(:atomics.compare_exchange(a, 1, 7, 9))
    show(:atomics.get(a, 1))
    :atomics.put(a, 2, @max)
    show(:atomics.add_get(a, 2, 1) == @min)
    show(:atomics.info(a) |> Map.delete(:memory))

    u = :atomics.new(1, signed: false)
    show(:atomics.sub_get(u, 1, 1))
    show(:atomics.info(u) |> Map.delete(:memory))

    for f <- [
          fn -> :atomics.get(a, id(3)) end,
          fn -> :atomics.put(a, 1, id(@max + 1)) end,
          fn -> :atomics.new(id(0), []) end,
          fn -> :atomics.new(1, id([:x])) end,
          fn -> :atomics.get(id(:a), 1) end,
          fn -> :atomics.get(make_ref(), 1) end,
          fn -> :atomics.get(forged_ref(0x08000000), 1) end,
          fn -> :atomics.put(forged_ref(0x08000001), 1, 1) end,
          fn -> :counters.add(forged_ref(0x0FFFFFFF), 1, 1) end
        ],
        do: show(catching(f))
  end

  # A reference of this node that no call made.
  defp forged_ref(high) do
    <<131, 88, node_and_ids::binary>> = :erlang.term_to_binary(self())
    node = binary_part(node_and_ids, 0, byte_size(node_and_ids) - 12)
    :erlang.binary_to_term(<<131, 90, 0, 2, node::binary, 0::32, 0x10::32, high::32>>)
  end

  defp processes do
    c = :counters.new(1, [:write_concurrency])
    a = :atomics.new(1, [])

    1..20
    |> Enum.map(fn _ ->
      Task.async(fn ->
        for _ <- 1..500 do
          :counters.add(c, 1, 1)
          :atomics.add(a, 1, 2)
        end
      end)
    end)
    |> Enum.each(&Task.await/1)

    show({:counters.get(c, 1), :atomics.get(a, 1)})
  end

  defp terms do
    show(:persistent_term.put({:conf, 1}, {1, "a", [%{b: 2.5}]}))
    show(:persistent_term.get({:conf, 1}))
    show(:persistent_term.put_new({:conf, 1}, {1, "a", [%{b: 2.5}]}))
    show(catching(fn -> :persistent_term.put_new({:conf, 1}, :other) end))
    show(:persistent_term.put_new({:conf, 2}, 2))
    show(Enum.filter(:persistent_term.get(), &match?({{:conf, _}, _}, &1)) |> Enum.sort())
    show(:persistent_term.erase({:conf, 1}))
    show(:persistent_term.erase({:conf, 1}))
    show(:persistent_term.get({:conf, 1}, :none))
    show(catching(fn -> :persistent_term.get({:conf, 1}) end))
    show(:persistent_term.info() |> Map.keys() |> Enum.sort())

    for n <- 1..2000, do: :persistent_term.put(:conf, List.duplicate(n, 10))
    show(:persistent_term.get(:conf))
  end

  defp catching(f) do
    f.()
  catch
    class, reason -> {class, reason}
  end

  # Keeps the value unknown to the compiler.
  defp id(x), do: :erlang.binary_to_term(:erlang.term_to_binary(x))
  defp show(x), do: IO.inspect(x)
end
