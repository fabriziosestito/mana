defmodule Conf.Ets do
  @moduledoc """
  ets match specs: repeated variables, every form of result term, and the
  errors for a bad spec. The rows are enough to collect in the middle of a
  select. Then the life of a table: options, names, deletion, the rows of each
  kind of table, atomic inserts, what other processes may do with a table, and
  what becomes of it when its owner dies. Last, the patterns with a map,
  whereis, and the walks over a table.
  """

  import Bitwise

  def go do
    t = :ets.new(:conf_ets, [:set])
    :ets.insert(t, [{1, :a, 1}, {2, :b, 3}, {3, %{k: 1}, 9}])

    for spec <- specs() do
      result =
        try do
          Enum.sort(:ets.select(t, spec))
        rescue
          ArgumentError -> :badarg
        end

      :erlang.display(result)
    end

    :erlang.display(Enum.sort(:ets.match(t, {:"$1", :_, :"$1"})))
    :erlang.display(Enum.sort(:ets.match(t, {:"$2", :"$1", :_})))
    :erlang.display(:ets.select_count(t, [{{:"$1", :_, :"$1"}, [], [true]}]))
    :erlang.display(:ets.select_count(t, [{{:"$1", :_, :_}, [], [:"$1"]}]))
    :erlang.display(:ets.select_delete(t, [{{:"$1", :_, :_}, [], [false]}]))
    :erlang.display(:ets.select_delete(t, [{{2, :_, :_}, [], [true]}]))
    :erlang.display(Enum.sort(:ets.select(t, [{{:"$1", :_, :_}, [], [:"$1"]}])))

    big = :ets.new(:conf_ets_big, [:set])
    for i <- 1..500, do: :ets.insert(big, {i, "row #{i}", [i]})
    spec = [{{:"$1", :"$2", :"$3"}, [], [{{:"$1", [:"$2", {{:"$3"}}], {:const, {:lit, "x"}}}}]}]

    ok =
      Enum.all?(1..20, fn _ ->
        rows = Enum.sort(:ets.select(big, spec))
        rows == for(i <- 1..500, do: {i, ["row #{i}", {[i]}], {:lit, "x"}})
      end)

    :erlang.display(ok)
    # Two tables of one name are two tables unless they are named.
    a = :ets.new(:conf_ets_dup, [:set])
    b = :ets.new(:conf_ets_dup, [:set])
    :ets.insert(a, {:k, 1})
    :erlang.display({a == b, :ets.lookup(b, :k), :ets.lookup(a, :k), is_reference(a)})
    :erlang.display(:ets.new(:conf_ets_named, [:named_table]))
    :erlang.display(held_across_lookup(big, "held " <> Integer.to_string(500)))
    options()
    unknown_tables()
    Enum.each([:set, :ordered_set, :bag, :duplicate_bag], &rows/1)
    protection()
    owners()
    map_keys()
    traversal()
    :ok
  end

  defp try_badarg(f) do
    f.()
  rescue
    ArgumentError -> :badarg
  end

  defp show(label, f), do: :erlang.display({label, try_badarg(f)})

  defp options do
    good = [
      [],
      [:set, :bag],
      [:compressed, :public],
      [keypos: 2],
      [read_concurrency: true, write_concurrency: :auto, decentralized_counters: false],
      [heir: :none],
      [heir: self()],
      [{:heir, self(), %{a: 1}}]
    ]

    bad = [
      :set,
      [:foo],
      [:set | :bag],
      ["set"],
      [{:set}],
      [keypos: 0],
      [keypos: -1],
      [keypos: 1.0],
      [keypos: :a],
      [read_concurrency: :auto],
      [read_concurrency: 1],
      [write_concurrency: 1],
      [decentralized_counters: :auto],
      [named_table: true],
      [{:keypos, 1, 2}],
      [heir: :nobody],
      [{:heir, :none, 1}],
      [{:heir, :nobody, 1}],
      [unknown: 1]
    ]

    for opts <- good, do: show(:new, fn -> is_reference(:ets.new(:conf_ets_opts, opts)) end)
    for opts <- bad, do: show(:new, fn -> :ets.new(:conf_ets_opts, opts) end)
    show(:new_name, fn -> :ets.new("name", []) end)
    show(:new_name, fn -> :ets.new("name", [:named_table]) end)

    show(:name_taken, fn -> :ets.new(:conf_ets_named, [:named_table]) end)
    :ets.insert(:conf_ets_named, {:old, 1})
    show(:delete, fn -> :ets.delete(:conf_ets_named) end)
    show(:info, fn -> :ets.info(:conf_ets_named) end)
    show(:name_free, fn -> :ets.new(:conf_ets_named, [:named_table, :bag, keypos: 2]) end)
    show(:empty, fn -> :ets.lookup(:conf_ets_named, :old) end)
    show(:keypos, fn -> :ets.insert(:conf_ets_named, [{1, :k}, {2, :k}, {3, :l, 0}]) end)
    show(:keypos, fn -> :ets.lookup(:conf_ets_named, :k) end)
    show(:keypos, fn -> :ets.lookup_element(:conf_ets_named, :l, 3) end)
    show(:keypos, fn -> :ets.member(:conf_ets_named, 1) end)
    show(:keypos, fn -> :ets.insert(:conf_ets_named, {1}) end)
    show(:keypos, fn -> :ets.delete_object(:conf_ets_named, {1}) end)
    show(:keypos, fn -> :ets.delete_object(:conf_ets_named, {1, :k}) end)
    show(:keypos, fn -> :ets.take(:conf_ets_named, :k) end)
  end

  defp unknown_tables do
    deleted = :ets.new(:conf_ets_deleted, [])
    :ets.insert(deleted, {1, 2})
    show(:delete, fn -> :ets.delete(deleted) end)
    show(:info, fn -> :ets.info(deleted) end)
    show(:info, fn -> :ets.info(1) end)

    for tab <- [deleted, :conf_ets_unknown, "table"] do
      for f <- [
            &:ets.delete/1,
            &:ets.insert(&1, {1, 2}),
            &:ets.insert(&1, []),
            &:ets.insert_new(&1, {1, 2}),
            &:ets.lookup(&1, 1),
            &:ets.lookup_element(&1, 1, 2),
            &:ets.lookup_element(&1, 1, 2, :default),
            &:ets.member(&1, 1),
            &:ets.take(&1, 1),
            &:ets.delete(&1, 1),
            &:ets.delete_object(&1, {1, 2}),
            &:ets.match(&1, :_),
            &:ets.match_delete(&1, :_),
            &:ets.select(&1, [{:_, [], [true]}]),
            &:ets.select_count(&1, [{:_, [], [true]}]),
            &:ets.select_delete(&1, [{:_, [], [true]}])
          ] do
        show(:unknown, fn -> f.(tab) end)
      end
    end
  end

  defp rows(kind) do
    t = :ets.new(:conf_ets_rows, [kind])
    all = fn -> Enum.sort(:ets.select(t, [{:_, [], [:"$_"]}])) end
    show(kind, fn -> :ets.insert(t, [{1, :a}, {1, :b}, {1, :a}, {1.0, :c}, {2, :d}]) end)
    show(kind, fn -> :ets.insert(t, [{0.0, :zero}, {-0.0, :minus}, {{1, [2.0]}, :t}]) end)
    show(kind, all)
    keys = [1, 1.0, 2, 2.0, 0.0, -0.0, {1, [2.0]}, {1, [2]}, {1.0, [2]}, :none]
    for k <- keys, do: show(kind, fn -> {k, :ets.lookup(t, k), :ets.member(t, k)} end)

    for {k, pos} <- [{1, 2}, {1, 1}, {1, 3}, {1, 0}, {1, :a}, {9, 2}, {9, 3}, {9, 0}, {9, 1.0}] do
      show(kind, fn -> :ets.lookup_element(t, k, pos) end)
      show(kind, fn -> :ets.lookup_element(t, k, pos, :default) end)
    end

    for new <- [[], {1, :x}, {7, :x}, [{8, 1}, {2, 2}], [{8, 1}, {8, 2}, {8, 1}, {8, 3}], {8, 4}] do
      show(kind, fn -> :ets.insert_new(t, new) end)
    end

    show(kind, fn -> {:ets.lookup(t, 7), :ets.lookup(t, 8), :ets.lookup(t, 2)} end)

    # A bad element leaves the table as it was.
    for objs <- [[{70, 1}, :bad], [{70, 1}, {}], [{70, 1} | {71, 1}], :bad, {}, [[{70, 1}]]] do
      show(kind, fn -> :ets.insert(t, objs) end)
      show(kind, fn -> :ets.insert_new(t, objs) end)
    end

    show(kind, fn -> :ets.lookup(t, 70) end)

    for obj <- [{1, :none}, {1.0, :a}, {1, :a}, {8, 1}, {}, 5] do
      show(kind, fn -> {:ets.delete_object(t, obj), all.()} end)
    end

    show(kind, fn -> {:ets.take(t, 1.0), :ets.take(t, 1.0), :ets.take(t, 1), all.()} end)
    show(kind, fn -> {:ets.delete(t, 2), :ets.delete(t, 2), all.()} end)
    show(kind, fn -> {:ets.match(t, {8, :"$1"}), :ets.match_delete(t, {8, :_}), all.()} end)
    show(kind, fn -> {:ets.select_delete(t, [{:_, [], [true]}]), all.()} end)
    show(kind, fn -> {:ets.insert(t, {1, :again}), all.(), :ets.delete(t)} end)
  end

  # The only call that allocates is a BIF, so the frame depends on it.
  defp held_across_lookup(big, held) do
    for i <- 1..500, reduce: 0 do
      n ->
        pair = {held, :ets.lookup(big, i), Integer.to_charlist(i)}
        if elem(pair, 0) == held and elem(pair, 1) != [], do: n + 1, else: n
    end
  end

  defp specs do
    vars = {:"$1", :"$2", :_}

    [
      [{{:"$1", :_, :"$1"}, [], [:"$_"]}],
      [{vars, [], [[:"$1", :"$2"]]}],
      [{vars, [], [{{:"$1", [:"$2", {{:"$2"}}]}}]}],
      [{vars, [], [{:const, {:"$1"}}]}],
      [{vars, [], [{:foo, :"$1"}]}],
      [{vars, [], [:"$$"]}],
      [{vars, [], [:x, :"$1"]}],
      [{vars, [], [%{k: :"$1"}]}],
      [{vars, [], []}],
      [{vars, [], [:"$9"]}],
      [{vars, [], [{{}}]}],
      [{:"$1", [], [:"$1"]}],
      [{{:"$1", %{k: :"$2"}, :_}, [], [{{:"$1", :"$2"}}]}],
      [{{1, :_, :_}, [], [:one]}, {{:"$1", :_, :_}, [], [:"$1"]}],
      :bad
    ]
  end

  # Runs `f` in a new process and returns its result.
  defp elsewhere(f) do
    me = self()
    spawn(fn -> send(me, {:elsewhere, try_badarg(f)}) end)

    receive do
      {:elsewhere, result} -> result
    end
  end

  defp protection do
    for access <- [[], [:protected], [:private], [:public], [:public, :private]] do
      t = :ets.new(:conf_ets_access, access)
      :ets.insert(t, [{1, :a}, {2, :b}])

      for f <- [
            &:ets.lookup(&1, 1),
            &:ets.lookup_element(&1, 1, 2),
            &:ets.lookup_element(&1, 9, 2, :default),
            &:ets.member(&1, 1),
            &:ets.match(&1, {1, :"$1"}),
            &:ets.select(&1, [{{1, :"$1"}, [], [:"$1"]}]),
            &:ets.select_count(&1, [{:_, [], [true]}]),
            &(:ets.info(&1) == :undefined),
            &:ets.insert(&1, []),
            &:ets.insert(&1, {3, :c}),
            &:ets.insert_new(&1, {4, :d}),
            &:ets.take(&1, 1),
            &:ets.delete(&1, 2),
            &:ets.delete_object(&1, {3, :c}),
            &:ets.match_delete(&1, {5, :_}),
            &:ets.select_delete(&1, [{{4, :_}, [], [true]}]),
            &:ets.delete/1
          ] do
        :erlang.display({access, elsewhere(fn -> f.(t) end)})
      end

      :erlang.display({access, try_badarg(fn -> Enum.sort(:ets.lookup(t, 1)) end)})
    end

    concurrent_access()
  end

  defp concurrent_access do
    t = :ets.new(:conf_ets_shared, [:public])
    bag = :ets.new(:conf_ets_shared, [:public, :bag])
    me = self()

    pids =
      for p <- 1..8 do
        spawn(fn ->
          won =
            Enum.count(1..300, fn i ->
              true = :ets.insert(t, {{p, i}, "row #{i}", [p | i]})
              [{_, _, [^p | ^i]}] = :ets.lookup(t, {p, i})
              true = :ets.insert(bag, [{:all, {p, i}}, {i, p}])
              if rem(i, 3) == 0, do: :ets.delete(t, {p, i})
              :ets.insert_new(t, {{:first, i}, p})
            end)

          send(me, {:done, self(), won})
        end)
      end

    won =
      for pid <- pids do
        receive do
          {:done, ^pid, won} -> won
        end
      end

    :erlang.display({:won, Enum.sum(won)})
    :erlang.display({:left, :ets.select_count(t, [{{{:"$1", :"$2"}, :_, :_}, [], [true]}])})
    :erlang.display({:bag, length(:ets.lookup(bag, :all)), Enum.sort(:ets.lookup(bag, 7))})
  end

  # Runs `f` in a new process, and returns after that process is dead.
  defp dies(f) do
    {pid, ref} = spawn_monitor(f)

    receive do
      {:DOWN, ^ref, :process, ^pid, reason} -> {pid, reason}
    end
  end

  # What this process gets, without the pid of the old owner.
  defp transfer(from) do
    receive do
      {:"ETS-TRANSFER", tab, pid, data} -> {tab, pid == from, data}
    after
      0 -> :no_transfer
    end
  end

  defp owners do
    me = self()
    big = {:data, String.duplicate("x", 100), Enum.to_list(1..5)}
    {dead, _} = dies(fn -> :ok end)

    killed = fn ->
      Process.exit(self(), :kill)
      Process.sleep(:infinity)
    end

    # A table without a living heir dies with its owner, however that ends.
    for ending <- [
          fn -> :ok end,
          fn -> exit(:shutdown) end,
          killed
        ],
        opts <- [[], [heir: :none], [{:heir, dead, 1}]] do
      {_, reason} =
        dies(fn ->
          t = :ets.new(:conf_ets_owned, [:named_table, :public | opts])
          :ets.insert(t, {1, 2})
          send(me, {:id, :ets.new(:conf_ets_owned, [:public])})
          ending.()
        end)

      id = receive(do: ({:id, id} -> id))
      :erlang.display({reason, :ets.info(:conf_ets_owned), :ets.info(id)})
      show(:owned, fn -> :ets.lookup(:conf_ets_owned, 1) end)
      show(:owned, fn -> :ets.insert(id, {1, 2}) end)
    end

    # The heir gets the table, with a message if the option has data.
    for heir <- [{:heir, me, big}, {:heir, me}] do
      {from, _} =
        dies(fn ->
          :ets.new(:conf_ets_heir, [:named_table, :private, heir])
          :ets.insert(:conf_ets_heir, for(i <- 1..100, do: {i, "row #{i}"}))
        end)

      :erlang.display(transfer(from))
      show(:heir, fn -> :ets.lookup(:conf_ets_heir, 77) end)
      show(:heir, fn -> :ets.insert(:conf_ets_heir, {1, 2}) end)
      show(:heir, fn -> :ets.delete(:conf_ets_heir) end)
    end

    # The heir stays the heir after a gift, so the table comes back.
    t = :ets.new(:conf_ets_gift, [{:heir, me, :back}])
    :ets.insert(t, {1, 2})

    {child, ref} =
      spawn_monitor(fn ->
        receive do
          {:"ETS-TRANSFER", tab, from, data} ->
            send(me, {:got, tab == t, from == me, data == big, :ets.insert(t, {3, 4})})
        end

        receive(do: (:stop -> :ok))
      end)

    show(:give_away, fn -> :ets.give_away(t, child, big) end)
    receive(do: ({:got, _, _, _, _} = got -> :erlang.display(got)))
    show(:given, fn -> :ets.lookup(t, 3) end)
    show(:given, fn -> :ets.insert(t, {5, 6}) end)
    show(:given, fn -> :ets.give_away(t, child, 1) end)
    send(child, :stop)
    receive(do: ({:DOWN, ^ref, _, _, reason} -> :erlang.display(reason)))
    {tab, from_child, data} = transfer(child)
    :erlang.display({:back, tab == t, from_child, data})
    show(:back, fn -> :ets.insert(t, {5, 6}) end)
    show(:give_away, fn -> :ets.give_away(t, me, 1) end)
    show(:give_away, fn -> :ets.give_away(t, dead, 1) end)
    show(:give_away, fn -> :ets.give_away(t, :nobody, 1) end)
    show(:give_away, fn -> :ets.give_away(:conf_ets_unknown, dead, 1) end)
    show(:give_away, fn -> elsewhere(fn -> :ets.give_away(t, me, 1) end) end)

    # Tables vanish while this process reads them.
    for _ <- 1..200 do
      spawn(fn ->
        brief = :ets.new(:conf_ets_brief, [])
        :ets.insert(brief, {1, :row})
        send(me, {:brief, brief})
      end)
    end

    found =
      for _ <- 1..200 do
        brief = receive(do: ({:brief, brief} -> brief))
        try_badarg(fn -> :ets.lookup(brief, 1) end)
      end

    :erlang.display(Enum.all?(found, &(&1 in [:badarg, [{1, :row}]])))
  end

  # A variable as a map key is an error, and one inside a key is a literal.
  defp map_keys do
    t = :ets.new(:conf_ets_maps, [])
    :ets.insert(t, [{1, %{a: 1, b: 2}}, {2, %{{:_} => 1}}, {%{k: 1}, []}, {3, [%{a: 1}]}])

    for pat <- [
          {:_, %{_: 1}},
          {:_, %{:"$1" => 1}},
          {%{:"$1" => 1}, :_},
          {:_, [%{_: 1}]},
          {:_, %{a: %{_: 1}}},
          %{_: 1},
          {:_, %{{:_} => 1}},
          {:_, %{{:"$1"} => :_}},
          {:_, %{[:_] => 1}},
          {:_, %{%{_: 1} => 1}},
          {:"$1", %{a: :"$2"}},
          {:"$1", %{a: 1, b: :_}},
          {:"$1", %{b: :"$2", c: :_}},
          {:"$1", %{}},
          {%{k: :"$1"}, :_},
          {:"$1", [%{a: :"$1"}]},
          %{a: 1}
        ] do
      show(:map_match, fn -> Enum.sort(:ets.match(t, pat)) end)
      # The key of each row, because display/1 prints a map in any order.
      show(:map_select, fn ->
        Enum.sort(for row <- :ets.select(t, [{pat, [], [:"$_"]}]), do: elem(row, 0))
      end)

      show(:map_count, fn -> :ets.select_count(t, [{pat, [], [true]}]) end)
      show(:map_delete, fn -> :ets.select_delete(t, [{pat, [], [false]}]) end)
    end

    show(:map_delete, fn -> :ets.match_delete(t, {:_, %{_: 1}}) end)
    show(:map_delete, fn -> :ets.match_delete(t, {:_, %{a: 1}}) end)
    show(:map_left, fn -> Enum.sort(:ets.match(t, {:"$1", :_})) end)
  end

  defp walk(t, start, step), do: Enum.reverse(walk(t, start.(t), step, []))
  defp walk(_, :"$end_of_table", _, acc), do: acc
  defp walk(t, key, step, acc), do: walk(t, step.(t, key), step, [key | acc])

  defp traversal do
    show(:whereis, fn -> :ets.whereis(:conf_ets_unknown) end)
    show(:whereis, fn -> :ets.whereis("name") end)
    :ets.new(:conf_ets_where, [:named_table, :private])
    id = :ets.whereis(:conf_ets_where)
    show(:whereis, fn -> {is_reference(id), id == :ets.whereis(:conf_ets_where)} end)
    show(:whereis, fn -> elsewhere(fn -> id == :ets.whereis(:conf_ets_where) end) end)
    show(:whereis, fn -> :ets.whereis(id) end)
    show(:whereis, fn -> {:ets.insert(id, {1, 2}), :ets.lookup(:conf_ets_where, 1)} end)
    show(:whereis, fn -> {:ets.delete(id), :ets.whereis(:conf_ets_where)} end)

    keys = [3, 1.5, :b, 1, "bin", [1, 2], {2, 1}, {9}, :a, 2.0, [], %{a: 1}, 1 <<< 70, -4, 0.0]

    for kind <- [:set, :bag, :duplicate_bag, :ordered_set] do
      t = :ets.new(:conf_ets_walk, [kind, keypos: 2])

      show(kind, fn ->
        {:ets.first(t), :ets.last(t), :ets.tab2list(t), try_badarg(fn -> :ets.next(t, 1) end)}
      end)

      for k <- keys, do: :ets.insert(t, [{:x, k}, {:y, k}])
      # Only an ordered_set has an order to compare.
      sort = if kind == :ordered_set, do: & &1, else: &Enum.sort/1
      show(kind, fn -> sort.(walk(t, &:ets.first/1, &:ets.next/2)) end)
      show(kind, fn -> sort.(walk(t, &:ets.last/1, &:ets.prev/2)) end)
      show(kind, fn -> sort.(:ets.tab2list(t)) end)
      show(kind, fn -> sort.(:ets.match(t, {:_, :"$1"})) end)
      show(kind, fn -> sort.(:ets.select(t, [{{:"$1", :"$2"}, [], [{{:"$2", :"$1"}}]}])) end)
      show(kind, fn -> :ets.first(t) == :ets.last(t) end)

      # A key that is not in the table.
      for k <- [1.0, 2, 1.75, -0.0, :aa, -100, "zzz", {3, 0}] do
        show(kind, fn -> :ets.next(t, k) end)
        show(kind, fn -> :ets.prev(t, k) end)
      end

      for f <- [
            &:ets.first/1,
            &:ets.last/1,
            &:ets.next(&1, 1),
            &:ets.prev(&1, 1),
            &:ets.tab2list/1
          ] do
        show(:gone, fn -> f.(:conf_ets_where) end)
      end
    end

    # 1 and 1.0 are one key, and the last row to come gives the key.
    t = :ets.new(:conf_ets_same, [:ordered_set])
    :ets.insert(t, [{1, :int}, {2, :int}, {1.0, :float}])
    show(:same, fn -> {:ets.first(t), :ets.next(t, 1), :ets.prev(t, 2), :ets.tab2list(t)} end)
    show(:same, fn -> {:ets.match(t, {1, :"$1"}), :ets.match(t, {1.0, :"$1"})} end)
    show(:same, fn -> {:ets.insert_new(t, {2.0, :new}), :ets.member(t, 2.0)} end)
    show(:same, fn -> {:ets.delete(t, 1), :ets.tab2list(t)} end)

    big = :ets.new(:conf_ets_walk, [:ordered_set])
    for i <- 1..2000, do: :ets.insert(big, {rem(i * 7919, 2000), i})
    show(:big, fn -> walk(big, &:ets.first/1, &:ets.next/2) == Enum.to_list(0..1999) end)
    show(:big, fn -> walk(big, &:ets.last/1, &:ets.prev/2) == Enum.to_list(1999..0//-1) end)
  end
end
