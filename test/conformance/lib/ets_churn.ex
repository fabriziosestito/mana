defmodule Conf.EtsChurn do
  @moduledoc """
  Processes replace and delete rows, tables, persistent terms and environment
  values while others hold the old ones: in variables, messages, timers, funs,
  process dictionaries and other tables. A term says how to build it again, so
  its holder can check the contents later.
  """

  @keys 100
  @rounds 30

  def go do
    show(:held_rows, held_rows())
    show(:deleted_tables, Enum.map(1..150, &deleted_table/1))
    for type <- [:set, :ordered_set], do: show({:scans, type}, scans(type))
    show(:counters, counters())

    show(
      :persistent_terms,
      global_terms(&put_persistent/2, &:persistent_term.get({:conf_churn, &1}, nil))
    )

    show(:environment, global_terms(&put_env/2, &Application.get_env(:conf_churn, env_key(&1))))
    show(:messages, Enum.map(1..50, &transfers/1))
  end

  defp show(label, results) do
    :erlang.display({label, results |> List.wrap() |> List.flatten() |> Enum.uniq()})
  end

  defp key(i), do: {:key, i, "key-" <> Integer.to_string(i)}
  defp stamp(n), do: {:stamp, n, String.duplicate("s#{n}", 4)}

  # Every kind of term that can point into the memory of a row.
  defp row(i, gen) do
    <<_::binary-size(4), part::binary-size(20), _::binary>> =
      "row #{i} of #{gen}, and some padding"

    big = Bitwise.bsl(i, 80) + gen

    {key(i), gen, stamp(gen), [part, i, [gen | :improper]], %{i => gen, "gen" => {gen, part}},
     big, gen / 7, fn n -> {n, part, gen} end}
  end

  # update_element changes the stamp alone, so it can be of another row.
  defp valid?({{:key, i, _} = key, gen, stamp, list, map, big, float, fun}) do
    {:stamp, n, _} = stamp
    {same_key, _, _, same_list, same_map, same_big, same_float, same_fun} = row(i, gen)

    {key, stamp, list, map, big, float} ==
      {same_key, stamp(n), same_list, same_map, same_big, same_float} and
      fun.(1) == same_fun.(1)
  end

  defp all_valid?(rows), do: Enum.all?(rows, &valid?/1)

  defp garbage(n), do: 1..n |> Enum.map(&{&1, [&1]}) |> length()

  defp new_table(type) do
    t = :ets.new(:conf_churn, [type, :public])
    :ets.insert(t, for(i <- 1..@keys, do: row(i, 0)))
    t
  end

  defp churners(t) do
    for c <- 1..3 do
      Task.async(fn ->
        for gen <- 1..@rounds, i <- 1..@keys do
          case rem(i + gen + c, 7) do
            0 -> :ets.delete(t, key(i))
            1 -> true = all_valid?(:ets.take(t, key(i)))
            2 -> :ets.insert_new(t, row(i, gen))
            3 -> :ets.insert(t, [row(i, gen), row(i, gen + 1)])
            4 -> :ets.update_element(t, key(i), {3, stamp(gen)})
            _ -> :ets.insert(t, row(i, gen))
          end
        end

        true
      end)
    end
  end

  defp held_rows do
    t = new_table(:set)
    churners = churners(t)
    collector = Task.async(fn -> collect([]) end)

    holders =
      for h <- 1..3 do
        Task.async(fn -> hold(t, :ets.new(:conf_kept, []), collector.pid, h) end)
      end

    results = Enum.map(churners ++ holders, &Task.await(&1, :infinity))
    send(collector.pid, :done)
    :ets.delete(t)
    [results, Task.await(collector, :infinity)]
  end

  defp hold(t, kept, collector, h) do
    funs =
      for n <- 1..5, i <- 1..@keys, [row] <- [:ets.lookup(t, key(i))], rem(i + n, h + 1) == 0 do
        key = elem(row, 0)
        Process.put({n, elem(key, 2)}, elem(row, 4))
        Process.put({n, i}, row)
        :ets.insert(kept, {{n, i}, row, key})
        send(collector, {:row, row})
        Process.send_after(self(), {:late, elem(row, 3), row}, rem(i, 5))
        part = elem(row, 3)
        fn -> valid?(row) and part == elem(row, 3) and key == elem(row, 0) end
      end

    garbage(20_000)

    late =
      for _ <- funs, do: receive(do: ({:late, part, row} -> valid?(row) and part == elem(row, 3)))

    dict =
      for {{_, i}, row} when is_integer(i) <- Process.get(),
          do: valid?(row)

    maps =
      for {{_, "key-" <> i}, %{"gen" => {gen, _}} = map} <- Process.get() do
        map == elem(row(String.to_integer(i), gen), 4)
      end

    stored = for {{_, i}, row, key} <- :ets.tab2list(kept), do: valid?(row) and key == key(i)
    [Enum.map(funs, & &1.()), late, dict, maps, stored]
  end

  defp collect(rows) do
    receive do
      {:row, row} -> collect([row | rows])
      :done -> all_valid?(rows)
    end
  end

  # A small table loses its rows at once, and everything that it gave stays.
  defp deleted_table(n) do
    type = Enum.at([:set, :ordered_set, :bag, :duplicate_bag], rem(n, 4))
    t = :ets.new(:conf_churn, [type])
    :ets.insert(t, for(i <- 1..20, do: row(i, n)))
    rows = :ets.tab2list(t)
    keys = for [key] <- :ets.match(t, {:"$1", :_, :_, :_, :_, :_, :_, :_}), do: key
    {some, _} = continuation = :ets.match_object(t, {:_, n, :_, :_, :_, :_, :_, :_}, 5)
    found = :ets.lookup(t, key(7))
    first = :ets.first(t)
    parts = :ets.lookup_element(t, key(3), 4)

    if rem(n, 2) == 0, do: :ets.delete(t), else: :ets.delete_all_objects(t)
    garbage(2_000)

    [
      all_valid?(rows ++ some ++ found),
      Enum.sort(keys) == Enum.sort(for i <- 1..20, do: key(i)),
      first in keys,
      parts == elem(row(3, n), 3) or parts == [elem(row(3, n), 3)],
      tuple_size(continuation) == 2
    ]
  end

  defp scans(type) do
    t = new_table(type)
    churners = churners(t)
    any = {:_, :_, :_, :_, :_, :_, :_, :_}
    vars = List.to_tuple(for i <- 1..8, do: :"$#{i}")

    scans = [
      fn _ -> all_valid?(:ets.tab2list(t)) end,
      fn _ -> all_valid?(chunks(:ets.match_object(t, any, 7))) end,
      fn _ -> all_valid?(chunks(:ets.select(t, [{any, [], [:"$_"]}], 40))) end,
      fn _ ->
        Enum.all?(:ets.select(t, [{vars, [{:>, :"$7", 1.0}], [{{:"$1", :"$4"}}]}]), &pair?/1)
      end,
      fn _ -> :ets.foldl(fn row, ok -> valid?(row) and garbage(20) == 20 and ok end, true, t) end,
      fn n ->
        spec = [
          {vars, [{:"=:=", {:rem, :"$2", 5}, rem(n, 5)}],
           [{put_elem(vars, 2, {:const, stamp(n)})}]}
        ]

        :ets.select_replace(t, spec) >= 0
      end,
      fn n ->
        :ets.select_delete(t, [{vars, [{:"=:=", {:rem, :"$2", 11}, rem(n, 11)}], [true]}]) >= 0
      end,
      fn n -> :ets.select_count(t, [{vars, [{:>, {:*, :"$7", 1.5}, n}], [true]}]) >= 0 end,
      fn _ ->
        :ets.safe_fixtable(t, true)
        keys = walk(t, :ets.first(t), [])
        :ets.safe_fixtable(t, false)
        garbage(500)
        Enum.all?(keys, fn {:key, i, _} = key -> key == key(i) end)
      end
    ]

    scanners =
      for scan <- scans do
        Task.async(fn -> Enum.map(1..25, scan) end)
      end

    results = Enum.map(churners ++ scanners, &Task.await(&1, :infinity))
    [results, all_valid?(:ets.tab2list(t)), :ets.info(t, :size) == length(:ets.tab2list(t))]
  end

  defp pair?({{:key, i, _} = key, [part, i, [gen | :improper]]}) do
    key == key(i) and part == hd(elem(row(i, gen), 3))
  end

  defp chunks(:"$end_of_table"), do: []

  defp chunks({rows, continuation}) do
    garbage(50)
    rows ++ chunks(:ets.select(continuation))
  end

  defp walk(_, :"$end_of_table", keys), do: keys
  defp walk(t, key, keys), do: walk(t, :ets.next(t, key), [key | keys])

  defp counters do
    t = :ets.new(:conf_churn, [:public])
    big = Bitwise.bsl(1, 90)
    list = Enum.to_list(1..30)
    :ets.insert(t, {"hits", 0, list, big})

    updaters =
      for _ <- 1..4 do
        Task.async(fn ->
          for n <- 1..3000,
              rem(:ets.update_counter(t, "hits", [{2, 1}, {4, 1}]) |> hd(), 50) == 0 do
            [row] = :ets.lookup(t, "hits")
            :ets.update_counter(t, {:new, rem(n, 9)}, {2, 1}, {nil, big, row})
            row
          end
        end)
      end

    rows = Enum.flat_map(updaters, &Task.await(&1, :infinity))
    [last] = :ets.lookup(t, "hits")
    new = for {{:new, _}, n, {_, _, held, _}} <- :ets.tab2list(t), do: {n - big, held == list}

    [
      {elem(last, 1), elem(last, 3) - big},
      Enum.all?(rows, fn {key, n, held, sum} -> {key, held, sum} == {"hits", list, big + n} end),
      length(rows),
      Enum.sum(for {n, true} <- new, do: n)
    ]
  end

  # A holder keeps values that the writers replace.
  defp global_terms(put, get) do
    writers =
      for w <- 1..2 do
        Task.async(fn ->
          for gen <- 1..150, i <- 1..5, do: put.(i, if(rem(gen + i, 9) != w, do: row(i, gen)))
          true
        end)
      end

    readers =
      for _ <- 1..3 do
        Task.async(fn ->
          rows = for _ <- 1..150, i <- 1..5, row = get.(i), do: row
          garbage(10_000)
          all_valid?(rows)
        end)
      end

    results = Enum.map(writers ++ readers, &Task.await(&1, :infinity))
    for i <- 1..5, do: put.(i, nil)
    [results, for(i <- 1..5, do: get.(i))]
  end

  defp put_persistent(i, nil), do: :persistent_term.erase({:conf_churn, i})
  defp put_persistent(i, row), do: :persistent_term.put({:conf_churn, i}, row)

  defp put_env(i, nil), do: Application.delete_env(:conf_churn, env_key(i))
  defp put_env(i, row), do: Application.put_env(:conf_churn, env_key(i), row)

  defp env_key(i), do: Enum.at([:a, :b, :c, :d, :e], i - 1)

  # The data of an heir, of a gift and of a timer, and the tag of a monitor.
  defp transfers(n) do
    me = self()

    {pid, ref} =
      :erlang.spawn_opt(
        fn ->
          t = :ets.new(:conf_churn, [{:heir, me, row(1, n)}])
          :ets.insert(t, row(2, n))
          given = :ets.new(:conf_churn, [{:heir, me, row(3, n)}])
          :ets.setopts(given, {:heir, me, row(4, n)})
          :ets.give_away(given, me, row(5, n))
          Process.send_after(me, {:timer, row(6, n)}, 1)
          Process.cancel_timer(Process.send_after(me, {:timer, row(7, n)}, 60_000))
        end,
        [{:monitor, [{:tag, {:tag, row(8, n)}}]}]
      )

    rows =
      for _ <- 1..4 do
        receive do
          {:"ETS-TRANSFER", t, ^pid, data} ->
            rows = :ets.tab2list(t)
            :ets.delete(t)
            [data | rows]

          {:timer, row} ->
            [row]

          {{:tag, row}, ^ref, :process, ^pid, :normal} ->
            [row]
        end
      end

    garbage(1_000)
    rows = Enum.concat(rows)
    [all_valid?(rows), rows |> Enum.map(&elem(elem(&1, 0), 1)) |> Enum.sort()]
  end
end
