defmodule Conf.EtsTables do
  @moduledoc """
  What ets tells about its tables, the folds, the counters and the updates of
  one element, fixed tables, and the functions that change a whole table.
  """

  import Bitwise

  def go do
    info()
    folds()
    counters()
    elements()
    racing_counters()
    fixed()
    whole_tables()
    :ok
  end

  defp show(label, f) do
    result =
      try do
        f.()
      rescue
        ArgumentError -> :badarg
      end

    :erlang.display({label, result})
  end

  defp info do
    me = self()

    for {name, opts, rows} <- [
          {:conf_info, [], [{1, 2}]},
          {:conf_info, [:named_table, :public, :bag, :compressed], [{1, 2}, {1, 3}, {2, 2}]},
          {:conf_info_a, [:ordered_set, :private, keypos: 2, read_concurrency: true], []},
          {:conf_info_b, [:duplicate_bag, heir: me, write_concurrency: true], [{1, 2}, {1, 2}]}
        ] do
      t = :ets.new(name, opts)
      :ets.insert(t, rows)
      info = :ets.info(t)
      :erlang.display(Keyword.keys(info))
      # The numbers of words and the options of the locks are free to differ.
      free = [:id, :memory, :write_concurrency, :decentralized_counters, :owner, :heir]
      :erlang.display(Keyword.drop(info, free))

      show(:owner, fn -> {info[:owner] == me, info[:heir] in [:none, me], info[:memory] > 0} end)
      show(:id, fn -> {is_reference(info[:id]), :ets.info(info[:id], :name)} end)
      show(:same, fn -> Enum.all?(info, fn {k, v} -> :ets.info(t, k) == v end) end)
      show(:fixed, fn -> for i <- [:fixed, :safe_fixed, :binary], do: :ets.info(t, i) end)
      show(:unknown, fn -> :ets.info(t, :colour) end)
      show(:unknown, fn -> :ets.info(t, "size") end)
    end

    for t <- [:conf_info_none, 7, "t"] do
      show(:none, fn -> :ets.info(t) end)
      show(:none, fn -> :ets.info(t, :size) end)
    end

    # The size follows every way to change a table.
    t = :ets.new(:conf_size, [:duplicate_bag])
    size = fn label, f -> show(label, fn -> {f.(), :ets.info(t, :size)} end) end
    size.(:insert, fn -> :ets.insert(t, [{1, 1}, {1, 1}, {1, 2}, {2, 1}, {3, 1}, {4, 1}]) end)
    size.(:delete_object, fn -> :ets.delete_object(t, {1, 1}) end)
    size.(:delete, fn -> :ets.delete(t, 2) end)
    size.(:take, fn -> :ets.take(t, 1) end)
    size.(:match_delete, fn -> :ets.match_delete(t, {3, :_}) end)
    size.(:insert_new, fn -> :ets.insert_new(t, [{4, 1}, {5, 1}]) end)
    size.(:insert_new, fn -> :ets.insert_new(t, [{6, 1}, {5, 1}]) end)
    size.(:select_delete, fn -> :ets.select_delete(t, [{{:"$1", 1}, [{:>, :"$1", 5}], [true]}]) end)
    size.(:delete_all, fn -> :ets.delete_all_objects(t) end)

    show(:all, fn ->
      all = :ets.all()
      {t in all, :conf_info in all, length(all) == length(Enum.uniq(all))}
    end)
  end

  defp folds do
    for kind <- [:set, :ordered_set, :bag] do
      t = :ets.new(:conf_fold, [kind])
      show(kind, fn -> :ets.foldl(fn _, acc -> acc + 1 end, 0, t) end)
      :ets.insert(t, for(i <- 1..50, do: {i, i * i}))
      show(kind, fn -> :ets.foldl(fn {_, v}, acc -> acc + v end, 0, t) end)
      rows = :ets.foldr(&[&1 | &2], [], t)
      show(kind, fn -> {length(rows), Enum.sort(rows) == Enum.sort(:ets.tab2list(t))} end)
      if kind == :ordered_set, do: show(kind, fn -> rows == :ets.tab2list(t) end)

      # The function of a fold may delete the row that it has.
      show(kind, fn ->
        n = :ets.foldl(fn {k, _}, n -> :ets.delete(t, k) && n + 1 end, 0, t)
        {n, :ets.info(t, :size), :ets.info(t, :fixed)}
      end)

      show(kind, fn -> :ets.foldl(fn _, _ -> :ok end, 0, :conf_fold_none) end)
      :ets.insert(t, {1, 1})

      show(kind, fn ->
        caught = catch_throw(fn -> :ets.foldl(fn _, _ -> throw(:out) end, 0, t) end)
        {caught, :ets.info(t, :fixed)}
      end)

      show(kind, fn -> {:ets.first_lookup(t), :ets.next_lookup(t, 1), :ets.last_lookup(t)} end)
      show(kind, fn -> :ets.prev_lookup(t, 1) end)
      show(kind, fn -> :ets.slot(t, -1) end)
    end
  end

  defp catch_throw(f) do
    f.()
  catch
    value -> {:caught, value}
  end

  defp counters do
    for kind <- [:set, :ordered_set, :bag] do
      t = :ets.new(:conf_counter, [kind])
      :ets.insert(t, [{:c, 5, 10, "text"}, {:big, 1_152_921_504_606_846_975, 1}])

      for op <- [
            1,
            -3,
            {2, 1},
            {3, 5},
            {2, 3, 8, 0},
            {2, -5, 0, 7},
            {3, 0, 1, 2},
            [{2, 1}, {3, 1}, {2, 1}],
            [],
            [{2, 1}, {4, 1}],
            [{2, 1}, {9, 1}],
            1.0,
            :x,
            {1, 1},
            {0, 1},
            {5, 1},
            {4, 1},
            {2, :a},
            {2, 1, 2},
            {2, 1, :a, 0},
            {2, 1, 9, :a},
            [1]
          ] do
        show({kind, op}, fn -> :ets.update_counter(t, :c, op) end)
      end

      show(:row, fn -> :ets.lookup(t, :c) end)
      show(:big, fn -> :ets.update_counter(t, :big, 1) end)
      show(:big, fn -> :ets.update_counter(t, :big, [{2, 1 <<< 70}, {3, 1}]) end)
      show(:big, fn -> :ets.update_counter(t, :big, -(1 <<< 70)) end)
      show(:none, fn -> :ets.update_counter(t, :none, 1) end)
      show(:default, fn -> :ets.update_counter(t, :new, 3, {:ignored, 10, "x"}) end)
      show(:default, fn -> :ets.update_counter(t, :new, {2, 3}, {:ignored, 10, "x"}) end)
      show(:default, fn -> :ets.update_counter(t, :bad, 3, {:ignored}) end)
      show(:default, fn -> :ets.update_counter(t, :bad, 3, :none) end)
      show(:default, fn -> :ets.update_counter(t, :new, 3, :none) end)
      show(:default, fn -> :ets.update_counter(t, :bad, {3, 1}, {:ignored, 1, "x"}) end)
      show(:rows, fn -> Enum.sort(:ets.tab2list(t)) end)
      show(:size, fn -> :ets.info(t, :size) end)
    end

    t = :ets.new(:conf_counter, [])
    :ets.insert(t, {1, 1})
    me = self()
    spawn(fn -> send(me, try(do: :ets.update_counter(t, 1, 1), rescue: (e -> e.__struct__))) end)
    receive(do: (other -> :erlang.display(other)))
  end

  defp elements do
    for kind <- [:set, :ordered_set, :duplicate_bag] do
      t = :ets.new(:conf_element, [kind])
      :ets.insert(t, {:e, 1, [2]})

      for spec <- [
            {2, "new"},
            {3, {:deep, ["er", 1.5]}},
            [{2, :a}, {3, :b}, {2, :c}],
            [],
            {1, :key},
            {4, :x},
            {0, :x},
            :x,
            {2},
            [{2, :kept_out}, {9, 1}],
            {:a, 1}
          ] do
        show({kind, spec}, fn -> {:ets.update_element(t, :e, spec), :ets.lookup(t, :e)} end)
      end

      show(:row, fn -> :ets.lookup(t, :e) end)
      show(:none, fn -> :ets.update_element(t, :none, {2, 1}) end)
      show(:none, fn -> :ets.update_element(t, :none, {1, 1}) end)

      for spec <- [:bad, [], [:bad], {2}, {:a, 1}, {9, 1}, [{2, 1} | :x]] do
        show({:none, spec}, fn -> :ets.update_element(t, :none, spec) end)
        show({:default, spec}, fn -> :ets.update_element(t, {:d, spec}, spec, {:ignored, 1, 2}) end)
      end

      show(:default, fn -> :ets.update_element(t, :new, {2, 5}, {:ignored, 1, 2}) end)
      show(:default, fn -> :ets.update_element(t, :new, {3, 6}, {:ignored, 1, 2}) end)
      show(:default, fn -> :ets.update_element(t, :bad, {4, 6}, {:ignored, 1, 2}) end)
      show(:default, fn -> :ets.update_element(t, :bad, {2, 6}, :none) end)
      show(:rows, fn -> Enum.sort(:ets.tab2list(t)) end)
    end
  end

  # No update of a counter gets lost.
  defp racing_counters do
    t = :ets.new(:conf_race, [:public])
    me = self()

    pids =
      for p <- 1..8 do
        spawn(fn ->
          for i <- 1..500 do
            :ets.update_counter(t, :shared, {2, 1}, {:shared, 0, nil})
            :ets.update_counter(t, :shared, [{2, 2}, {2, -1}])
            :ets.update_element(t, :shared, {3, {p, i}})
            :ets.update_counter(t, {:own, rem(i, 5)}, 1, {:_, 0})
          end

          send(me, {:done, self()})
        end)
      end

    for pid <- pids, do: receive(do: ({:done, ^pid} -> :ok))

    show(:race, fn ->
      [{:shared, n, {_, 500}}] = :ets.lookup(t, :shared)
      n
    end)

    show(:race, fn -> for i <- 0..4, do: :ets.lookup_element(t, {:own, i}, 2) end)
  end

  defp fixed do
    t = :ets.new(:conf_fixed, [:public])
    :ets.insert(t, for(i <- 1..20, do: {i, i}))
    me = self()
    show(:fix, fn -> :ets.safe_fixtable(t, true) end)
    show(:fix, fn -> :ets.safe_fixtable(t, true) end)

    show(:fixed, fn ->
      {{mega, sec, micro}, [{^me, 2}]} = :ets.info(t, :safe_fixed)
      {time, [{^me, 2}]} = :ets.info(t, :safe_fixed_monotonic_time)
      {Enum.all?([mega, sec, micro, time], &is_integer/1), :ets.info(t, :fixed)}
    end)

    # A walk goes on from a key that is gone.
    show(:walk, fn -> walk(t, :ets.first(t), 0) end)
    show(:size, fn -> :ets.info(t, :size) end)
    show(:unfix, fn -> {:ets.safe_fixtable(t, false), :ets.info(t, :fixed)} end)
    show(:unfix, fn -> {:ets.safe_fixtable(t, false), :ets.info(t, :fixed)} end)
    show(:unfix, fn -> :ets.safe_fixtable(t, false) end)
    show(:unfix, fn -> :ets.info(t, :safe_fixed) end)
    show(:next, fn -> :ets.next(t, 1) end)
    show(:bad, fn -> :ets.safe_fixtable(t, :yes) end)
    show(:bad, fn -> :ets.safe_fixtable(:conf_fixed_none, true) end)

    # The table is free again when the process that fixed it dies.
    {pid, ref} =
      spawn_monitor(fn ->
        :ets.safe_fixtable(t, true)
        send(me, {:fixed, :ets.info(t, :fixed)})
      end)

    receive(do: ({:fixed, fixed} -> :erlang.display(fixed)))
    receive(do: ({:DOWN, ^ref, :process, ^pid, reason} -> :erlang.display(reason)))
    show(:dead, fn -> free_again(t, 100) end)
  end

  defp free_again(_, 0), do: false

  defp free_again(t, n) do
    if :ets.info(t, :fixed) do
      Process.sleep(5)
      free_again(t, n - 1)
    else
      true
    end
  end

  defp walk(_, :"$end_of_table", n), do: n

  defp walk(t, key, n) do
    :ets.delete(t, key)
    walk(t, :ets.next(t, key), n + 1)
  end

  defp whole_tables do
    t = :ets.new(:conf_whole, [])
    :ets.insert(t, [{1, 2}, {2, 3}])
    show(:rename, fn -> :ets.rename(t, :conf_other) == :conf_other end)
    show(:rename, fn -> {:ets.info(t, :name), :ets.whereis(:conf_other)} end)
    :ets.new(:conf_named, [:named_table])
    :ets.insert(:conf_named, {:a, 1})
    show(:rename, fn -> :ets.rename(:conf_named, :conf_renamed) end)
    show(:rename, fn -> :ets.lookup(:conf_renamed, :a) end)
    show(:rename, fn -> :ets.lookup(:conf_named, :a) end)
    show(:rename, fn -> :ets.new(:conf_named, [:named_table]) end)
    show(:rename, fn -> :ets.rename(:conf_named, :conf_renamed) end)
    show(:rename, fn -> :ets.rename(:conf_named, "name") end)
    show(:rename, fn -> :ets.rename(:conf_unknown, :conf_x) end)

    show(:setopts, fn -> :ets.setopts(t, {:heir, self(), :data}) end)
    show(:setopts, fn -> :ets.info(t, :heir) == self() end)
    show(:setopts, fn -> :ets.setopts(t, heir: :none, protection: :private) end)
    show(:setopts, fn -> {:ets.info(t, :heir), :ets.info(t, :protection)} end)
    show(:setopts, fn -> :ets.setopts(t, keypos: 2) end)
    show(:setopts, fn -> :ets.setopts(t, protection: :open) end)
    show(:setopts, fn -> :ets.setopts(t, []) end)

    bag = :ets.new(:conf_tables, [:duplicate_bag])
    :ets.insert(bag, [{1, :a}, {1, :b}, {1, :a}, {2, :b}, {1, :c}, {3, :a}])
    show(:replace, fn -> :ets.select_replace(bag, [{{:"$1", :a}, [], [{{:"$1", :z}}]}]) end)
    show(:replace, fn -> Enum.map(1..3, &:ets.lookup(bag, &1)) end)
    show(:replace, fn -> :ets.select_replace(bag, [{{:"$1", :_}, [], [{{:"$1", "same"}}]}]) end)
    show(:replace, fn -> {:ets.info(bag, :size), :ets.lookup(bag, 1)} end)

    show(:delete_all, fn -> {:ets.delete_all_objects(t), :ets.tab2list(t)} end)
    show(:delete_all, fn -> :ets.delete_all_objects(:conf_unknown) end)
    show(:init, fn -> :ets.init_table(t, fn :read -> {[{1, 1}, {2, 2}], fn _ -> :end_of_input end} end) end)
    show(:init, fn -> Enum.sort(:ets.tab2list(t)) end)
    to = :ets.new(:conf_to, [])
    show(:from, fn -> {:ets.insert(to, :ets.tab2list(t)), :ets.info(to, :size)} end)
  end
end
