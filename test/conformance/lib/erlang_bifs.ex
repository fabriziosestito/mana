defmodule Conf.ErlangBifs do
  @moduledoc """
  BIFs of :erlang, :binary and :erts_debug that library code seldom calls:
  tuples, checksums, :erlang.phash/2, and dates.
  """

  def go do
    binaries()
    tuples()
    lists()
    checksums()
    phash()
    dates()
    names()
  end

  defp binaries do
    show(:binary.part("hello", {1, 2}))
    show(:binary.part("hello", {5, -2}))
    show(:erlang.binary_part("hello", {0, 5}))
    for p <- [{4, 2}, {0, -1}, {1}, :a], do: show(catching(fn -> :binary.part("hello", id(p)) end))
    show(:binary.replace("a-b-c", "-", "+"))
    show(:binary.replace("a-b-c", "-", "+", [:global]))
    show(:binary.replace("a-b-c", ["-", "b"], "<>", [:global, insert_replaced: 1]))
    show(:binary.replace("a-b-c", "-", fn m -> m <> m end, [:global]))
    show(:binary.replace("a-b-c", "-", "+", scope: {2, 2}))
    show(:binary.replace("abc", "x", "+"))

    one = :binary.compile_pattern("a")
    some = :binary.compile_pattern(["\t", " "])
    show({elem(one, 0), elem(some, 0)})
    show(:binary.match("cba", one))
    show(:binary.matches("a b\tc", some))
    show(:binary.split("a b\tc", some, [:global]))
    show(String.split("a b\tc", some))
    show(String.replace("banana", one, "o"))
    show(String.contains?("xa", one))
    for p <- [[], "", [""], :a, ["a", :b]], do: show(catching(fn -> :binary.compile_pattern(id(p)) end))

    show(binary_slice("hello", 1..3))
    show(binary_slice("hello", 1..-2//1))
    show(binary_slice("hello", 3..1//1))
    show(binary_slice("hello", 0..100))
    show(binary_slice("hello", -3..-1))
    show(binary_slice("hello", 1, 2))
    show(:erlang.bitstring_to_list("ab"))
    show({:erlang.size("abc"), :erlang.size({1, 2}), catching(fn -> :erlang.size(id([])) end)})
    show(:erlang.external_size([1, "a", :b, 1.5, %{a: 2 ** 70}]))
    show(:erts_debug.flat_size([1, 2]))
    show({:erts_debug.same(1, 1), :erts_debug.same([1], id([1]))})
  end

  defp tuples do
    show(Tuple.insert_at({1, 2}, 0, 0))
    show(Tuple.insert_at({1, 2}, 2, [:z]))
    show(Tuple.delete_at({1, "two", 3}, 1))
    show(Tuple.duplicate("a", 3))
    show(Tuple.duplicate(1, 0))
    show(:erlang.append_element({1}, {2}))
    show(:erlang.make_tuple(2, "x"))
    show(:erlang.make_tuple(4, [], [{2, "two"}, {4, :d}, {2, :again}]))
    show({:erlang.is_record({:a, 1}, :a), :erlang.is_record({:a, 1}, :a, 2), :erlang.is_record([], :a)})

    for f <- [
          fn -> Tuple.insert_at(id({}), id(1), 1) end,
          fn -> Tuple.insert_at(id([]), id(0), 1) end,
          fn -> Tuple.delete_at(id({}), id(0)) end,
          fn -> Tuple.duplicate(1, id(-1)) end,
          fn -> :erlang.append_element(id(1), 2) end,
          fn -> :erlang.make_tuple(2, 0, id([{3, 1}])) end,
          fn -> :erlang.make_tuple(2, 0, id([1])) end,
          fn -> :erlang.is_record({:a}, id(1)) end
        ],
        do: show(catching(f))

    # Many short tuples, for the collector.
    show(Enum.reduce(1..5000, {}, fn n, t -> if tuple_size(t) > 50, do: {}, else: Tuple.insert_at(t, 0, [n]) end))
  end

  defp lists do
    show(:erlang.append([1], [2]))
    show(:erlang.append([1], 2))
    show(:erlang.subtract([1, 2, 1], [1]))
    show(catching(fn -> :erlang.append(id(1), []) end))
    pid = self()

    spawn_link(fn ->
      Process.put(:a, 1)
      Process.put(:b, 1)
      keys = Enum.sort(:erlang.get_keys(1))
      send(pid, {keys, Enum.sort(:erlang.erase()), Process.get()})
    end)

    receive do: (m -> show(m))
  end

  defp checksums do
    show({:erlang.crc32("abc"), :erlang.crc32(["a", ?b, [["c"]]]), :erlang.crc32(1, "abc")})
    show(:erlang.crc32(:erlang.crc32("a"), "bc"))
    show(:erlang.crc32_combine(:erlang.crc32("ab"), :erlang.crc32("cde"), 3))
    show({:erlang.adler32("abc"), :erlang.adler32(1, "abc"), :erlang.adler32("")})
    show(:erlang.adler32_combine(:erlang.adler32("ab"), :erlang.adler32("cde"), 3))
    c = :erlang.md5_init() |> :erlang.md5_update("a") |> :erlang.md5_update([?b, "c"])
    show(:erlang.md5_final(c) == :erlang.md5("abc"))

    for f <- [
          fn -> :erlang.crc32(id(:a)) end,
          fn -> :erlang.crc32(id(-1), "a") end,
          fn -> :erlang.adler32(id(2 ** 32), "a") end,
          fn -> :erlang.md5_update(id("state"), "a") end
        ],
        do: show(catching(f))
  end

  # The result is specified, unlike that of phash2. :dict and version 1 of
  # :sets depend on it.
  defp phash do
    range = 2 ** 32

    terms =
      [0, 1, -1, 5, 255, 256, -300, 1_234_567_890_123, -1_234_567_890_123] ++
        [2 ** 59, 2 ** 60, 2 ** 63, 2 ** 64, -(2 ** 64), 3 ** 100, -(3 ** 100)] ++
        [:a, :ab, nil, true, :héllo, :日本, :"", [], [1], [1, 2, 3], ~c"abc", [:a, :b]] ++
        [[[1], 2], [300], [1 | 2], [[] | :a], {}, {1}, {:a, 1, "x"}, "", "a", "abcdefgh"] ++
        [1.0, -2.5, 0.0, 1.0e300, [1.5], [1, :a, 2, 300, "b" | {}]]

    for t <- terms, do: show({t, :erlang.phash(t, range)})
    show(:erlang.phash(:a, 1))
    for r <- [0, 2 ** 32 + 1, :a], do: show(catching(fn -> :erlang.phash(1, id(r)) end))
  end

  defp dates do
    {date, _} = :erlang.localtime()
    show(:erlang.date() == date)
    {h, m, s} = :erlang.time()
    show(h in 0..23 and m in 0..59 and s in 0..60)
    a = :erlang.now()
    times = [a | Enum.map(1..1000, fn _ -> :erlang.now() end)]
    show(times == Enum.uniq(Enum.sort(times)))
    {mega, sec, micro} = :erlang.timestamp()
    show(abs(mega * 1_000_000 + sec - System.system_time(:second)) <= 1 and micro in 0..999_999)
    offset = :erlang.time_offset()
    show(abs(:erlang.monotonic_time() + offset - :erlang.system_time()) < 1_000_000_000)
    show(is_integer(:erlang.time_offset(:second)))
    show(catching(fn -> :erlang.time_offset(id(:nope)) end))
  end

  # A call through a run time name takes another path in the runtime.
  defp names do
    erl = id(:erlang)

    for {f, args} <- [
          append_element: [{1}, 2],
          insert_element: [1, {1}, "x"],
          delete_element: [1, {1, 2}],
          make_tuple: [2, :x],
          make_tuple: [2, :x, [{1, :y}]],
          crc32: ["abc"],
          crc32: [1, "abc"],
          adler32: ["abc"],
          phash: ["abc", 1000],
          binary_part: ["abc", {1, 1}],
          size: [{1}],
          append: [[1], [2]],
          is_record: [{:a}, :a],
          external_size: ["abc"]
        ],
        do: show(apply(erl, id(f), args))

    show(apply(id(:binary), id(:part), ["abc", {1, 1}]))
    show(Enum.map(["abc"], &:erlang.crc32/1))
  end

  defp catching(f) do
    f.()
  catch
    class, reason -> {class, reason}
  end

  # Keeps the value unknown to the compiler.
  defp id(x), do: :erlang.binary_to_term(:erlang.term_to_binary(x))
  defp show(x), do: IO.inspect(x, charlists: :as_lists, limit: :infinity)
end
