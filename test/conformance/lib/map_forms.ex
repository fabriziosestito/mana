defmodule Conf.MapForms do
  @moduledoc """
  A map of more than 32 keys has another form than a small one. These programs
  cross the limit both ways through every operation, and compare maps that were
  made in different ways. Only `Conf.MapOrder` shows the order of large maps.
  """

  @kinds [
    0,
    -1,
    1.0,
    0.0,
    -0.0,
    1_000_000_000_000,
    576_460_752_303_423_487,
    576_460_752_303_423_488,
    -576_460_752_303_423_488,
    -576_460_752_303_423_489,
    1_152_921_504_606_846_975,
    1_152_921_504_606_846_976,
    -1_152_921_504_606_846_976,
    -1_152_921_504_606_846_977,
    1_267_650_600_228_229_401_496_703_205_376,
    -1_267_650_600_228_229_401_496_703_205_376,
    :atom,
    nil,
    :"an atom with more than sixteen bytes",
    "",
    "a",
    "a binary with more than sixteen bytes",
    [],
    [1],
    ~c"charlist",
    [1, 2 | 3],
    [[], [[]], {}],
    {},
    {1, {2, "three"}, [4.0]},
    {1_000_000_000_000_000_000, 1},
    &Enum.map/2
  ]

  Module.register_attribute(__MODULE__, :stored, persist: true)
  @stored %{b: [2], a: %{1 => "one"}}

  @table Map.new(1..40, &{"key #{&1}", %{name: {:row, &1}, tags: ["a", &1], empty: %{}}})
  @large Map.new(1..40, &{&1, Map.new(1..&1, fn i -> {i, i} end)})
  @mixed Map.new(@kinds -- [&Enum.map/2], &{&1, [&1]}) |> Map.merge(Map.new(1..20, &{{&1}, &1}))

  def go do
    grow_and_shrink()
    boundary()
    literal(:erlang.phash2(:x, 1))
    constants()
    equal()
    keys_of_every_kind()
    numbers()
    maps_as_keys()
    views()
    updates()
    merges()
    order()
    patterns(Map.new(1..100, &{&1, &1}))
    library()
    elsewhere()
    random()
    deep()
  end

  defp show(m), do: :erlang.display({map_size(m), m |> Map.to_list() |> Enum.sort()})

  defp grow_and_shrink do
    maps = Enum.scan(1..40, %{}, fn i, m -> Map.put(m, i, i * i) end)
    Enum.each(maps, &show/1)
    for m <- maps, do: :erlang.display(m == Map.new(1..map_size(m), fn i -> {i, i * i} end))

    Enum.reduce(40..1//-1, List.last(maps), fn i, m ->
      m = Map.delete(m, i)
      :erlang.display({map_size(m), m == Enum.at([%{} | maps], i - 1)})
      m
    end)
  end

  defp boundary do
    small = Map.new(1..32, &{&1, :v})
    large = Map.put(small, 33, :v)
    :erlang.display(:erlang.phash2(large))
    show(Map.delete(large, 7))
    :erlang.display(Map.pop(large, 33) == {:v, small})
    {value, rest} = :maps.take(33, large)
    :erlang.display({value, rest === small, :maps.take(34, large)})
    :erlang.display({Map.put(small, 32, :v) == small, map_size(Map.put(small, 32, :w))})
    :erlang.display({Map.put(large, 32, :v) == large, map_size(Map.put(large, 32, :w))})
    :erlang.display({Map.delete(large, 99) == large, Map.delete(small, 99) == small})
    twice = Enum.to_list(1..32) ++ Enum.to_list(1..32)
    show(Map.new(Enum.with_index(twice)))
    show(:maps.from_keys(twice, :v))
    show(Map.new(Enum.with_index(twice ++ [33])))
    show(:maps.from_keys([33 | twice], :v))
    show(Map.merge(Map.new(1..20, &{&1, :a}), Map.new(13..32, &{&1, :b})))
    show(Map.merge(Map.new(1..20, &{&1, :a}), Map.new(13..33, &{&1, :b})))
    show(Map.take(large, Enum.to_list(5..40)))
    show(Map.drop(large, [1, 2, 40]))
    :erlang.display(small == large)
    :erlang.display({small < large, large > small, %{100 => 1} < large})
  end

  # The compiler gets each key as a constant.
  defp literal(z) do
    map = %{
      1 => z,
      2 => 2,
      3 => 3,
      4 => 4,
      5 => 5,
      6 => 6,
      7 => 7,
      8 => 8,
      9 => 9,
      10 => 10,
      11 => 11,
      12 => 12,
      13 => 13,
      14 => 14,
      15 => 15,
      16 => 16,
      17 => 17,
      18 => 18,
      19 => 19,
      20 => 20,
      21 => 21,
      22 => 22,
      23 => 23,
      24 => 24,
      25 => 25,
      26 => 26,
      27 => 27,
      28 => 28,
      29 => 29,
      30 => 30,
      :a => 31,
      :b => 32,
      [] => [z]
    }

    show(map)
    again = Enum.reduce(Map.to_list(map), %{}, fn {k, v}, m -> Map.put(m, k, v) end)
    :erlang.display({map == again, map.a, map[[]], map[30], is_map_key(map, 31)})
    show(Map.delete(map, 30))

    constant = %{
      a1: 1,
      a2: 2,
      a3: 3,
      a4: 4,
      a5: 5,
      a6: 6,
      a7: 7,
      a8: 8,
      a9: 9,
      a10: 10,
      a11: 11,
      a12: 12,
      a13: 13,
      a14: 14,
      a15: 15,
      a16: 16,
      a17: 17,
      a18: 18,
      a19: 19,
      a20: 20,
      a21: 21,
      a22: 22,
      a23: 23,
      a24: 24,
      a25: 25,
      a26: 26,
      a27: 27,
      a28: 28,
      a29: 29,
      a30: 30,
      a31: 31,
      a32: 32,
      a33: 33,
      a34: 34
    }

    show(constant)
    made = Map.new(1..34, &{String.to_atom("a#{&1}"), &1})
    :erlang.display({constant == made, constant.a33, constant === Map.put(made, :a1, 1)})
  end

  # A constant map is built once, so nothing may change it.
  defp constants do
    for i <- 1..3 do
      map = table()
      %{name: name, tags: tags, empty: empty} = map["key 7"]
      :erlang.display({map_size(map), name, tags, empty, Map.put(map, "key 7", i)["key 7"]})
      :erlang.display({map == Map.new(Map.to_list(map)), map_size(Map.delete(map, "key 1"))})
    end

    [stored] = :proplists.get_value(:stored, __MODULE__.module_info(:attributes))
    :erlang.display({stored.a, stored.b, map_size(stored)})
    parent = self()
    for i <- 1..8, do: spawn(fn -> send(parent, {i, @mixed, map_size(@large)}) end)
    maps = for i <- 1..8, do: receive(do: ({^i, map, size} -> {map, size}))
    :erlang.display(Enum.all?(maps, &(&1 == {@mixed, 40})))
    for k <- @kinds -- [&Enum.map/2], do: :erlang.display({k, @mixed[k]})
    :erlang.display(for i <- [1, 32, 33, 40], do: map_size(@large[i]))
    :erlang.display({@table == %{}, :erlang.phash2(@table) == :erlang.phash2(table())})
  end

  defp table, do: @table

  # The values compare by value and the keys do not, at every depth.
  defp equal do
    for n <- [3, 32, 33, 500] do
      a = Map.new(1..n, &{&1, {&1, [&1]}})
      b = Map.new(n..1//-1, &{&1, {&1 * 1.0, [&1]}})
      c = Map.new(1..n, &{&1, %{&1 => &1}})
      d = Map.new(1..n, &{&1, %{&1 => &1 * 1.0}})
      e = Map.new(1..n, &{&1, %{(&1 * 1.0) => &1}})
      :erlang.display({n, a == b, a === b, a != b, c == d, c === d, c == e, d != e})
      :erlang.display({a == Map.put(b, n, nil), a == Map.delete(b, n), Map.put(a, 0, 1) == b})
      :erlang.display({a == Map.new(2..(n + 1), &{&1, {&1, [&1]}}), {[a], 1} == {[b], 1.0}})

      :erlang.display(
        {List.keyfind([{b, :found}], a, 0) != nil, a in [b], %{a => 1} == %{b => 1}}
      )
    end

    zeros = Map.new(1..40, &{&1, 0.0})
    :erlang.display({zeros == Map.new(1..40, &{&1, -0.0}), zeros === Map.new(1..40, &{&1, -0.0})})
    big = Map.new(1..40, &{&1, 1_267_650_600_228_229_401_496_703_205_376})
    :erlang.display({big == Map.new(1..40, &{&1, 1_267_650_600_228_229_401_496_703_205_376.0})})
  end

  defp keys_of_every_kind do
    filler = Map.new(1..40, &{{:filler, &1}, &1})
    map = Enum.reduce(@kinds, filler, &Map.put(&2, &1, {:is, &1}))
    :erlang.display({map_size(map), length(@kinds)})
    for k <- @kinds, do: :erlang.display({k, Map.fetch(map, k)})
    shuffled = @kinds |> Enum.reverse() |> Map.new(&{&1, {:is, &1}}) |> Map.merge(filler)
    :erlang.display({shuffled == map, :erlang.phash2(map) == :erlang.phash2(shuffled)})
    :erlang.display(Enum.reduce(@kinds, map, &Map.delete(&2, &1)) == filler)
  end

  defp numbers do
    filler = Map.new(2..40, &{&1, &1})
    map = filler |> Map.put(1, :integer) |> Map.put(1.0, :float)
    :erlang.display({map_size(map), map[1], map[1.0]})
    a = Map.put(filler, :k, 1)
    b = Map.put(filler, :k, 1.0)
    :erlang.display({a == b, a === b, a < b, a > b, a <= b})
    c = Map.put(filler, 1, :k)
    d = Map.put(filler, 1.0, :k)
    :erlang.display({c == d, c === d, c < d, c > d})
  end

  defp maps_as_keys do
    small = Map.new(1..5, &{&1, &1})
    large = Map.new(1..50, &{&1, &1})
    map = Map.new(1..40, &{&1, &1}) |> Map.put(small, :small) |> Map.put(large, :large)
    again = Enum.reduce(50..1//-1, %{}, &Map.put(&2, &1, &1))
    shrunk = Enum.reduce(51..90, Map.new(1..90, &{&1, &1}), &Map.delete(&2, &1))
    :erlang.display({map[small], map[large], map[again], map[shrunk], map[Map.put(large, 1, 2)]})
    nested = Map.new(1..40, &{{&1, large}, &1})
    :erlang.display({nested[{7, again}], nested[{41, again}]})
  end

  # The same bytes as a part of another binary and by themselves.
  defp views do
    text = Enum.map_join(1..60, ",", &"key-#{&1}-with-a-long-name")
    parts = :binary.split(text, ",", [:global])
    map = Map.new(parts, &{&1, byte_size(&1)})
    :erlang.display({map_size(map), map == Map.new(parts, &{:binary.copy(&1), byte_size(&1)})})
    :erlang.display(map["key-33-with-a-long-name"])
    :erlang.display(map[:binary.copy(Enum.at(parts, 8))])
  end

  defp updates do
    map = Map.new(1..100, &{&1, &1})
    :erlang.display(Enum.sum(Map.values(%{map | 5 => 1000, 99 => 0})))
    show(Map.take(%{map | 5 => 1000}, [4, 5, 6]))
    :erlang.display(:maps.update(7, :seven, map)[7])
    :erlang.display(Map.update(map, 101, 1, &(&1 + 1)) |> map_size())
    :erlang.display(Map.update!(map, 100, &(&1 + 1))[100])

    for f <- [
          fn -> %{map | 101 => 1} end,
          fn -> Map.fetch!(map, :nope) end,
          fn -> :maps.update(0, 1, map) end,
          fn -> :maps.get(0, map) end,
          fn -> :maps.update_with(0, & &1, map) end,
          fn -> :maps.next([-1 | map]) end,
          fn -> :maps.next([[:nope] | map]) end
        ] do
      try do
        f.()
        :erlang.display(:no_error)
      rescue
        e in KeyError -> :erlang.display({:key, e.key})
        e -> :erlang.display(e.__struct__)
      end
    end
  end

  defp merges do
    for {a, b} <- [
          {1..100, 50..150},
          {1..100, 1..100},
          {1..100, 40..60},
          {40..60, 1..100},
          {1..40, 200..240}
        ] do
      left = Map.new(a, &{&1, {:left, &1}})
      right = Map.new(b, &{&1, {:right, &1}})
      merged = Map.merge(left, right)
      show(merged)
      :erlang.display(merged == Enum.reduce(right, left, fn {k, v}, m -> Map.put(m, k, v) end))
      show(Map.merge(left, right, fn _, x, y -> {x, y} end))
      show(:maps.intersect(left, right))
    end

    map = Map.new(1..1000, &{&1, &1})
    :erlang.display({Map.merge(map, %{}) == map, Map.merge(%{}, map) == map})
    :erlang.display(Map.merge(map, Map.new(990..1010, &{&1, 0})) |> Map.values() |> Enum.sum())
  end

  defp order do
    base = Map.new(1..50, &{&1, &1})

    maps = [
      base,
      Map.put(base, 50, 0),
      Map.put(base, 1, 0),
      Map.put(base, 1, 1.0),
      base |> Map.delete(50) |> Map.put(51, 0),
      base |> Map.delete(1) |> Map.put(0, 0),
      base |> Map.delete(1) |> Map.put(:a, 0),
      base |> Map.delete(25) |> Map.put(25.0, 25),
      Map.put(base, 51, 51),
      Map.delete(base, 50),
      %{1 => 2},
      Map.put(base, 1, Map.put(base, 50, 0)),
      Map.put(base, 1, base)
    ]

    for a <- maps, do: :erlang.display(for(b <- maps, do: {a < b, a == b, a === b}))
    ranks = Map.new(Enum.with_index(maps))
    :erlang.display(maps |> Enum.sort() |> Enum.map(&ranks[&1]))
    :erlang.display(Enum.max(maps) |> map_size())
  end

  defp patterns(map) do
    :erlang.display(match(map))
    :erlang.display(match(Map.put(map, :a, 1)))
    :erlang.display(match(Map.put(map, "s", 1)))
    :erlang.display(match(Map.put(map, 1, %{map | 2 => :deep})))
    :erlang.display(match(%{}))
    :erlang.display(head(map))
    :erlang.display(head(Map.delete(map, 1)))
    key = {:k, 1}
    with_key = Map.put(map, key, :found)
    %{^key => value} = with_key
    :erlang.display(value)
    :erlang.display(match?(%{^key => _}, map))
    :erlang.display(is_map(map) and is_map_key(map, 50) and not is_map_key(map, 101))
    :erlang.display(guards(map))
    :erlang.display(guards(Map.take(map, [1, 2])))
  end

  defp match(%{a: a}), do: {:a, a}
  defp match(%{"s" => s}), do: {:s, s}
  defp match(%{1 => %{2 => x, 3 => y}}), do: {:nested, x, y}
  defp match(%{1 => x, 100 => y}), do: {x, y}
  defp match(%{}), do: :other

  defp head(%{1 => x} = m) when map_size(m) == 100, do: x
  defp head(m) when map_size(m) > 32, do: map_size(m)

  defp guards(m) when is_map(m) and :erlang.map_get(1, m) == 1 and map_size(m) > 32, do: :large
  defp guards(m) when is_map(m) and :erlang.map_get(1, m) == 1, do: :small

  defp library do
    map = Map.new(1..200, &{&1, rem(&1, 7)})
    show(:maps.filter(fn k, v -> v == 3 and k > 50 end, map))
    :erlang.display(:maps.map(fn k, v -> k * v end, map) |> Map.values() |> Enum.sum())
    show(Enum.group_by(1..40, & &1, &(&1 * 2)))
    show(Enum.frequencies_by(1..500, &rem(&1, 35)))
    :erlang.display(Enum.reduce(map, 0, fn {k, v}, acc -> acc + k * v end))
    {evens, odds} = Map.split_with(map, fn {k, _} -> rem(k, 2) == 0 end)
    :erlang.display({map_size(evens), map_size(odds), Map.merge(evens, odds) == map})

    :erlang.display(
      MapSet.new(1..100)
      |> MapSet.intersection(MapSet.new(50..150))
      |> MapSet.size()
    )

    :erlang.display(Map.intersect(map, Map.new(190..210, &{&1, :x})) |> Map.keys() |> Enum.sort())
    :erlang.display(:maps.to_list(:maps.iterator(map, :ordered)) == Enum.sort(Map.to_list(map)))
    :erlang.display(hd(:maps.to_list(:maps.iterator(map, :reversed))))
    :erlang.display({:erlang.phash2(map), :erlang.phash2({map, [map]}, 1000)})
    :erlang.display(:erlang.phash2(%{map | 1 => 1.0}))
  end

  # Large maps in tables, messages, match specs and terms of the process.
  defp elsewhere do
    map = Map.new(1..300, &{&1, {&1, "value #{&1}"}})
    table = :ets.new(:t, [:set, :public])
    :ets.insert(table, [{:map, map}, {map, :by_map}])
    [{:map, stored}] = :ets.lookup(table, :map)
    :erlang.display({stored == map, :ets.lookup(table, map) == [{map, :by_map}]})

    :erlang.display(
      :ets.select(table, [{{:map, :"$1"}, [{:is_map_key, 7, :"$1"}], [{:map_size, :"$1"}]}])
    )

    :erlang.display(:ets.select(table, [{{:map, %{7 => :"$1"}}, [], [:"$1"]}]))
    :erlang.display(:ets.select(table, [{{:map, :"$1"}, [], [{:map_get, 300, :"$1"}]}]))
    :erlang.display(:ets.match(table, {:map, %{299 => :"$1", 1 => {1, :_}}}))

    built = for i <- 1..35, into: %{}, do: {i, :"$1"}
    [made] = :ets.select(table, [{{:map, %{5 => :"$1"}}, [], [built]}])
    :erlang.display({map_size(made), made[35]})

    me = self()

    pids =
      for i <- 1..8 do
        spawn_link(fn ->
          receive do
            {:map, m} -> send(me, {i, Enum.reduce(1..100, m, &Map.put(&2, {i, &1}, &1))})
          end
        end)
      end

    Enum.each(pids, &send(&1, {:map, map}))

    for i <- 1..8 do
      receive do
        {^i, m} ->
          :erlang.display({i, map_size(m), Map.take(m, Map.keys(map)) == map, m[{i, 50}]})
      end
    end

    Process.put(:map, map)
    :erlang.garbage_collect()
    :erlang.display(Process.get(:map) == map)
    :persistent_term.put(:map, map)
    :erlang.display(:persistent_term.get(:map) == map)
    decoded = map |> :erlang.term_to_binary() |> :erlang.binary_to_term()
    :erlang.display({decoded == map, map_size(decoded), decoded[150]})
    small = Map.new(1..32, &{&1, &1})
    :erlang.display(small |> :erlang.term_to_binary() |> :erlang.binary_to_term() == small)
  end

  # Random updates against a list of pairs.
  defp random do
    steps = fn limit, count ->
      Enum.reduce(1..count, {%{}, [], 1}, fn _, {map, pairs, seed} ->
        seed = rem(seed * 1_103_515_245 + 12_345, 2_147_483_648)
        key = key(rem(div(seed, 65_536), limit))
        pairs = List.keydelete(pairs, key, 0)

        if rem(div(seed, 256), 5) < 3,
          do: {Map.put(map, key, seed), [{key, seed} | pairs], seed},
          else: {Map.delete(map, key), pairs, seed}
      end)
    end

    for {limit, count} <- [{50, 2000}, {60, 2000}, {400, 4000}] do
      {map, pairs, _} = steps.(limit, count)
      :erlang.display({map_size(map), map == Map.new(pairs), :erlang.phash2(map)})
      :erlang.display(Enum.sort(Map.to_list(map)) == Enum.sort(pairs))
    end
  end

  defp key(i) when rem(i, 3) == 0, do: i
  defp key(i) when rem(i, 3) == 1, do: "key #{i}"
  defp key(i), do: {i, [i]}

  defp deep do
    large = Map.new(1..40, &{&1, &1})
    nest = fn -> Enum.reduce(1..3000, 0, fn _, inner -> Map.put(large, 1, inner) end) end
    {a, b} = {nest.(), nest.()}
    :erlang.display({a == b, a === b, a < b, :erlang.phash2(a) == :erlang.phash2(b)})
  end
end
