defmodule Conf.MatchSpec do
  @moduledoc """
  Match specs of ets: every guard and body function, their errors, the calls
  with a limit and a continuation, `select_replace`, and compiled specs.
  """

  import Bitwise

  def go do
    guards()
    bodies()
    errors()
    variables()
    operators()
    invalid()
    limits()
    reverse()
    replace()
    compiled()
    under_pressure()
    registry()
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

  # The result of one guard, and of the same expression as the body.
  defp eval(row, head, expr) do
    t = :ets.new(:conf_ms, [])
    :ets.insert(t, row)

    show(expr, fn ->
      {:ets.select(t, [{head, [expr], [:yes]}]), :ets.select(t, [{head, [], [expr]}])}
    end)

    :ets.delete(t)
  end

  defp guards do
    ref = make_ref()

    row =
      {:k, 5, -2.5, "bin", [1, 2, 3], {:rec, 1}, %{a: 1}, ref, self(), true, &String.length/1}

    head = List.to_tuple([:k | for(i <- 1..10, do: :"$#{i}")])

    for test <- [
          :is_atom,
          :is_float,
          :is_integer,
          :is_list,
          :is_number,
          :is_pid,
          :is_port,
          :is_reference,
          :is_tuple,
          :is_map,
          :is_binary,
          :is_bitstring,
          :is_boolean,
          :is_function
        ] do
      t = :ets.new(:conf_ms, [])
      :ets.insert(t, row)
      holds = for i <- 1..10, :ets.select(t, [{head, [{test, :"$#{i}"}], [true]}]) == [true], do: i
      :erlang.display({test, holds})
    end

    for expr <- [
          {:is_function, :"$10", 1},
          {:is_function, :"$10", 2},
          {:is_function, :"$10", :a},
          {:is_record, :"$5", :rec, 2},
          {:is_record, :"$5", :rec, 3},
          {:is_record, :"$5", :other, 2},
          {:is_map_key, :a, :"$6"},
          {:is_map_key, :b, :"$6"},
          {:is_map_key, :a, :"$1"},
          {:==, :"$8", {:self}},
          {:==, {:node}, {:node, :"$8"}},
          {:==, :"$7", :"$7"},
          {:andalso, {:is_integer, :"$1"}, {:>, :"$1", 4}, {:<, :"$1", 6}},
          {:orelse, {:is_atom, :"$1"}, {:is_float, :"$1"}, {:is_list, :"$4"}},
          {:andalso, false, {:hd, :"$1"}},
          {:orelse, true, {:hd, :"$1"}},
          {:and, true, {:hd, :"$1"}},
          {:or, :"$9", {:const, :x}}
        ] do
      eval(row, head, expr)
    end

    # The guards of a clause must all hold, and the first clause wins.
    t = :ets.new(:conf_ms, [:ordered_set])
    :ets.insert(t, for(i <- 1..10, do: {i, rem(i, 3)}))

    show(:clauses, fn ->
      :ets.select(t, [
        {{:"$1", 0}, [], [{{:zero, :"$1"}}]},
        {{:"$1", :"$2"}, [{:>, :"$1", 3}, {:"=:=", :"$2", 1}], [{{:one, :"$1"}}]},
        {{:"$1", :_}, [{:>=, :"$1", 9}], [:"$1"]}
      ])
    end)
  end

  defp bodies do
    row = {:k, 7, 2.5, "abcdef", [1, 2], {4, 5, 6}, %{a: 1}}
    head = {:k, :"$1", :"$2", :"$3", :"$4", :"$5", :"$6"}

    for expr <- [
          {:hd, :"$4"},
          {:tl, :"$4"},
          {:hd, []},
          {:length, :"$4"},
          {:length, [1 | 2]},
          {:length, :"$1"},
          {:map_size, :"$6"},
          {:map_size, :"$5"},
          {:map_get, :a, :"$6"},
          {:map_get, :b, :"$6"},
          {:tuple_size, :"$5"},
          {:size, :"$5"},
          {:size, :"$3"},
          {:size, :"$1"},
          {:byte_size, :"$3"},
          {:bit_size, :"$3"},
          {:element, 2, :"$5"},
          {:element, 0, :"$5"},
          {:element, 4, :"$5"},
          {:binary_part, :"$3", 1, 2},
          {:binary_part, :"$3", {{4, -2}}},
          {:binary_part, :"$3", 4, 9},
          {:abs, -3},
          {:abs, :"$2"},
          {:round, :"$2"},
          {:trunc, :"$2"},
          {:floor, -2.5},
          {:ceil, :"$2"},
          {:float, :"$1"},
          {:max, :"$1", :"$2"},
          {:min, :"$1", :"$2"},
          {:const, {:"$1", :"$_"}},
          [:"$1", {{:"$2"}}, {{}}],
          {{:"$1", {:+, :"$1", 1}}},
          [{:+, :"$1", 1} | {:+, :"$1", 2}],
          {:hd, {:hd, :"$4"}}
        ] do
      eval(row, head, expr)
    end

    # Only the last expression counts, and an error in it gives 'EXIT'.
    t = :ets.new(:conf_ms, [])
    :ets.insert(t, {1, 0})
    show(:last, fn -> :ets.select(t, [{{:"$1", :"$2"}, [], [{:div, 1, 0}, 5]}]) end)
    show(:last, fn -> :ets.select(t, [{{:"$1", :"$2"}, [], [5, {:div, :"$1", :"$2"}]}]) end)
    show(:object, fn -> :ets.select(t, [{:_, [], [{{:row, :"$_", :"$$"}}]}]) end)
    show(:map, fn -> :ets.select(t, [{{:"$1", :"$2"}, [], [%{a: {:+, :"$1", 1}}]}]) end)
  end

  defp operators do
    for {a, b} <- [{7, 2}, {-7, 2}, {7, 0}, {1.5, 2}, {:a, 1}, {1, 1.0}, {1 <<< 80, 3}, {3, -1}],
        op <- [
          :+,
          :-,
          :*,
          :/,
          :div,
          :rem,
          :band,
          :bor,
          :bxor,
          :bsl,
          :bsr,
          :<,
          :"=<",
          :>,
          :>=,
          :==,
          :"/=",
          :"=:=",
          :"=/="
        ] do
      eval({:k, a, b}, {:k, :"$1", :"$2"}, {op, :"$1", :"$2"})
    end

    for a <- [true, false, 1], b <- [true, false, 1], op <- [:and, :or, :xor, :andalso, :orelse] do
      eval({:k, a, b}, {:k, :"$1", :"$2"}, {op, :"$1", :"$2"})
    end

    for a <- [true, false, 5, 1.5, :a], op <- [:not, :+, :-, :bnot, :and, :or, :andalso, :orelse] do
      eval({:k, a}, {:k, :"$1"}, {op, :"$1"})
    end
  end

  # In a body, only the call that fails becomes 'EXIT'. In a guard, an error makes
  # the whole guard false, also inside `orelse`.
  defp errors do
    t = :ets.new(:conf_ms, [])
    :ets.insert(t, {1, :x, 0})
    bad = {:length, :"$2"}

    for expr <- [
          bad,
          {{:"$1", bad}},
          [bad | :"$1"],
          [:"$1", bad, {:hd, []}],
          %{a: bad},
          %{bad => 1},
          %{bad => 1, {:hd, :"$2"} => 2},
          {:is_atom, bad},
          {:+, bad, 1},
          {:"/=", {:rem, 7, :"$3"}, 0},
          {:element, 1, {{bad, {{bad}}}}},
          {:andalso, bad, true},
          {:andalso, true, bad, true},
          {:andalso, true, bad},
          {:andalso, false, bad},
          {:andalso, true, 5},
          {:andalso, 5, true},
          {:orelse, bad, true},
          {:orelse, true, bad},
          {:orelse, false, bad},
          {{:"$1", {:andalso, 5, true}}},
          {:and, bad, true},
          {:or, true, bad},
          {:or, 5, true},
          {:not, 5},
          {:is_function, :"$2", -1},
          {:is_function, :"$2", 1_180_591_620_717_411_303_424},
          {:is_function, :"$2", :a},
          {:is_record, 1, "a", 1},
          {:is_record, 1, :a, -1},
          {:is_record, 1, :a, :b},
          {:is_record, {{:x}}, :x, 1},
          {:xor, true, bad},
          {{{:binary_part, :"$2", 0, 1}, {:map_get, :a, :"$2"}, {:element, 9, :"$_"}}},
          {{{:is_map_key, :a, :"$2"}, :"$_", :"$$"}}
        ] do
      show(expr, fn ->
        {:ets.select(t, [{{:"$1", :"$2", :"$3"}, [], [expr]}]),
         :ets.select(t, [{{:"$1", :"$2", :"$3"}, [expr], [:guard]}]),
         :ets.select(t, [{{:"$1", :"$2", :"$3"}, [], [expr, :"$1"]}])}
      end)
    end

    # BEAM counts and deletes the rows with the value true.
    for body <- [{:is_atom, bad}, bad, {:orelse, bad, true}] do
      spec = [{{:"$1", :"$2", :"$3"}, [], [body]}]
      :ets.insert(t, {1, :x, 0})
      show(:count, fn -> {:ets.select_count(t, spec), :ets.select_delete(t, spec)} end)
    end

    :ets.insert(t, {1, :x, 0})
    spec = [{{:"$1", :"$2", :"$3"}, [], [{{:"$1", bad, {:hd, :"$3"}}}]}]
    show(:replace, fn -> {:ets.select_replace(t, spec), :ets.tab2list(t)} end)
  end

  # Which atoms are variables, and which of them are the same one.
  defp variables do
    for name <- [:"$0", :"$1", :"$01", :"$00", :"$+1", :"$1a", :"$", :"$100000000", :"$2147483648",
                 :"$4294967295", :"$4294967296", :"$4294967297", :"$99999999999999999999"] do
      t = :ets.new(:conf_ms, [])
      :ets.insert(t, [{1, 2}, {3, 3}, {name, name}])

      show(name, fn ->
        {Enum.sort(:ets.match(t, {name, :_})), Enum.sort(:ets.match(t, {name, name})),
         Enum.sort(:ets.match(t, {:"$1", name})), Enum.sort(:ets.match(t, {:"$0", name}))}
      end)

      show(name, fn -> Enum.sort(:ets.select(t, [{{name, :_}, [], [{{name}}]}])) end)
      show(name, fn -> length(:ets.select(t, [{:_, [], [{{name}}]}])) end)
    end
  end

  defp invalid do
    t = :ets.new(:conf_ms, [])
    :ets.insert(t, {1, 2})

    for {guards, body} <- [
          {[{:atom_to_list, :"$1"}], [true]},
          {[{:setelement, 1, :"$_", 1}], [true]},
          {[{:is_record, :"$_", :a}], [true]},
          {[{:and}], [true]},
          {[{:hd}], [true]},
          {[{:hd, :"$1", 1}], [true]},
          {[{}], [true]},
          {[{1, 2}], [true]},
          {[:"$2"], [true]},
          {[:foo], [true]},
          {[1], [true]},
          {[], []},
          {[], :body},
          {:guard, [true]},
          {[], [{:nope, 1}]},
          {[], [{:a}]},
          {[], [:"$7"]},
          {[{:hd, []}], [true]}
        ] do
      show({guards, body}, fn -> :ets.select(t, [{{:"$1", :_}, guards, body}]) end)
      show(:count, fn -> :ets.select_count(t, [{{:"$1", :_}, guards, body}]) end)
    end

    for spec <- [[], [:x], [{:_, []}], [{:_, [], [true]} | :x], {:_, [], [true]}] do
      show(spec, fn -> :ets.select(t, spec) end)
    end
  end

  defp chunks({:"$end_of_table", _}, _), do: [:"$end_of_table"]
  defp chunks(:"$end_of_table", _), do: [:"$end_of_table"]
  defp chunks({rows, :"$end_of_table"}, _), do: [rows, :last]
  defp chunks({rows, continuation}, next), do: [rows | chunks(next.(continuation), next)]

  defp limits do
    for kind <- [:ordered_set, :set, :bag, :duplicate_bag], n <- [0, 1, 4, 5, 6] do
      t = :ets.new(:conf_ms, [kind])
      :ets.insert(t, for(i <- 1..n//1, do: {i, rem(i, 2)}))
      spec = [{{:"$1", :"$2"}, [{:>, :"$1", 1}], [:"$1"]}]

      for limit <- [1, 2, 3, 100] do
        # Only an ordered_set has an order to compare.
        shape = fn chunks ->
          if kind == :ordered_set,
            do: chunks,
            else: {Enum.map(chunks, &(is_list(&1) and length(&1))), Enum.sort(List.flatten(chunks))}
        end

        show({kind, n, limit}, fn -> shape.(chunks(:ets.select(t, spec, limit), &:ets.select/1)) end)
        show(:match, fn -> shape.(chunks(:ets.match(t, {:"$1", 0}, limit), &:ets.match/1)) end)

        show(:match_object, fn ->
          shape.(chunks(:ets.match_object(t, {:_, 1}, limit), &:ets.match_object/1))
        end)
      end
    end

    # A chunk can end inside the rows of one key.
    bag = :ets.new(:conf_ms, [:bag])
    :ets.insert(bag, for(i <- 1..7, do: {:key, i}))
    all = [{{:key, :"$1"}, [], [:"$1"]}]
    show(:one_key, fn ->
      chunks = chunks(:ets.select(bag, all, 3), &:ets.select/1)
      {Enum.map(chunks, &(is_list(&1) and length(&1))), Enum.sort(List.flatten(chunks))}
    end)

    t = :ets.new(:conf_ms, [:ordered_set, :public])
    :ets.insert(t, for(i <- 1..200, do: {i, rem(i, 50)}))
    rare = [{{:"$1", :"$2"}, [{:==, {:rem, :"$1", 70}, 0}], [:"$1"]}]
    show(:rare, fn -> chunks(:ets.select(t, rare, 1), &:ets.select/1) end)

    for limit <- [0, -1, :x, 1.0], do: show(:limit, fn -> :ets.select(t, rare, limit) end)
    show(:end, fn -> {:ets.select(:"$end_of_table"), :ets.match(:"$end_of_table")} end)
    for bad <- [:x, {}, {t, 1}, nil], do: show(:bad, fn -> :ets.select(bad) end)

    # A continuation holds for a table that changes, and for another process.
    {first, continuation} = :ets.select(t, [{{:"$1", :_}, [], [:"$1"]}], 3)
    :ets.delete(t, 3)
    :ets.delete(t, 4)
    show(:changed, fn -> {first, elem(:ets.select(continuation), 0)} end)
    show(:elsewhere, fn -> Task.await(Task.async(fn -> elem(:ets.select(continuation), 0) end)) end)
    show(:repaired, fn ->
      all = [{{:"$1", :_}, [], [:"$1"]}]
      elem(:ets.select(:ets.repair_continuation(continuation, all)), 0)
    end)

    :ets.delete(t)
    show(:deleted, fn -> :ets.select(continuation) end)
  end

  defp reverse do
    t = :ets.new(:conf_ms, [:ordered_set])
    :ets.insert(t, for(i <- 1..9, do: {i, rem(i, 2)}))
    odd = [{{:"$1", 1}, [], [:"$1"]}]
    show(:reverse, fn -> :ets.select_reverse(t, odd) end)
    show(:reverse, fn -> chunks(:ets.select_reverse(t, odd, 2), &:ets.select_reverse/1) end)
    set = :ets.new(:conf_ms, [])
    :ets.insert(set, [{1, 1}, {2, 0}, {3, 1}])
    show(:reverse, fn -> Enum.sort(:ets.select_reverse(set, odd)) end)
    show(:reverse, fn -> :ets.select_reverse(:conf_ms_none, odd) end)
  end

  defp replace do
    for kind <- [:set, :ordered_set, :bag] do
      t = :ets.new(:conf_ms, [kind])
      :ets.insert(t, for(i <- 1..5, do: {i, i * 10, "row #{i}"}))

      for spec <- [
            [{{:"$1", :"$2", :"$3"}, [{:>, :"$1", 3}], [{{:"$1", {:+, :"$2", 1}, :"$3"}}]}],
            [{{:"$1", :"$2", :"$3"}, [], [{{:"$2", :"$1", :"$3"}}]}],
            [{{2, :"$2", :_}, [], [{{2, :two, [:"$2"]}}]}],
            [{{2, :"$2", :_}, [], [{{{:const, 2}, :const, 2}}]}],
            [{{2, :_, :_}, [], [{{3, :two}}]}],
            [{{:"$1", :_, :_}, [{:==, :"$1", 1}], [:"$_"]}],
            [{:"$1", [], [:"$1"]}],
            [{{:"$1", :_, :_}, [], [:"$1"]}],
            []
          ] do
        show({kind, :replace}, fn -> :ets.select_replace(t, spec) end)
        show({kind, :rows}, fn -> Enum.sort(:ets.tab2list(t)) end)
      end
    end
  end

  defp compiled do
    spec = [{{:"$1", :"$2"}, [{:>, :"$2", 1}], [{{:"$2", :"$1"}}]}]
    compiled = :ets.match_spec_compile(spec)
    show(:compiled, fn -> {:ets.is_compiled_ms(compiled), :ets.is_compiled_ms(spec)} end)
    show(:run, fn -> :ets.match_spec_run([{:a, 1}, {:b, 2}, :c, {:d, 4}], compiled) end)
    show(:run, fn -> :ets.match_spec_run([], compiled) end)
    show(:run, fn -> :ets.match_spec_run([{:a, 2} | :b], compiled) end)
    show(:run, fn -> :ets.match_spec_run([{:a, 1}], spec) end)
    show(:compile, fn -> :ets.match_spec_compile([{:_, [{:nope}], [true]}]) end)
    show(:compile, fn -> :ets.match_spec_compile([]) end)
    show(:test_ms, fn -> elem(:ets.test_ms({:a, 0}, []), 0) end)

    for term <- [1, :a, [], "x", %{}, {}] do
      show({:test_ms, term}, fn -> :ets.test_ms(term, [{:_, [], [:"$_"]}]) end)
      show({:test_ms, term}, fn -> :ets.test_ms(term, [{:"$1", [{:is_atom, :"$1"}], [:"$$"]}]) end)
      show({:test_ms, term}, fn -> :ets.test_ms(term, spec) end)
    end

    show(:test_ms, fn -> :ets.test_ms({:a, 3}, spec) end)
    show(:test_ms, fn -> :ets.test_ms({:a, 0}, spec) end)
    show(:test_ms, fn -> elem(:ets.test_ms({:a, 0}, [{:_, [{:nope}], [true]}]), 0) end)
  end

  # The guards and the bodies allocate, so they collect in the middle of a scan.
  defp under_pressure do
    t = :ets.new(:conf_ms, [:ordered_set])
    :ets.insert(t, for(i <- 1..800, do: {i, "row #{i}", [i, i + 1]}))

    spec = [
      {{:"$1", :"$2", :"$3"}, [{:==, [{:rem, :"$1", 2} | :"$3"], [0, :"$1", {:+, :"$1", 1}]}],
       [{{{{:"$1", [:"$2"]}}, {:binary_part, :"$2", 0, 3}, %{key: :"$3"}}}]}
    ]

    expected = for i <- 1..800, rem(i, 2) == 0, do: {{i, ["row #{i}"]}, "row", %{key: [i, i + 1]}}

    show(:pressure, fn ->
      Enum.all?(1..10, fn _ ->
        :ets.select(t, spec) == expected and
          Enum.concat(Enum.filter(chunks(:ets.select(t, spec, 7), &:ets.select/1), &is_list/1)) ==
            expected
      end)
    end)

    double = [{{:"$1", :"$2", :_}, [], [{{:"$1", [:"$2", :"$2"], {{:"$1"}}}}]}]
    show(:pressure, fn -> :ets.select_replace(t, double) end)
    show(:pressure, fn -> :ets.lookup(t, 800) end)
    show(:pressure, fn -> :ets.select_count(t, [{:"$1", [{:==, {:element, 3, :"$1"}, {{77}}}], [true]}]) end)
    show(:pressure, fn -> :ets.select_delete(t, [{{:"$1", :_, :_}, [{:>, :"$1", 2}], [true]}]) end)
    show(:pressure, fn -> :ets.tab2list(t) end)
  end

  defp registry do
    for keys <- [:unique, :duplicate] do
      name = :"conf_registry_#{keys}"
      {:ok, _} = Registry.start_link(keys: keys, name: name)
      for i <- 1..5, do: {:ok, _} = Registry.register(name, {:key, i}, {:value, i, rem(i, 2)})
      me = self()

      show(:count, fn -> Registry.count(name) end)
      show(:match, fn -> Registry.match(name, {:key, 3}, {:value, :_, :_}) == [{me, {:value, 3, 1}}] end)
      show(:match, fn -> Registry.match(name, {:key, 3}, {:value, :_, 0}) end)

      show(:match, fn ->
        length(Registry.match(name, {:key, 3}, {:value, :"$1", :_}, [{:>, :"$1", 2}]))
      end)

      show(:count_match, fn -> Registry.count_match(name, {:key, 4}, {:value, :_, 0}) end)

      show(:select, fn ->
        spec = [{{:"$1", :"$2", {:value, :"$3", 1}}, [{:<, :"$3", 5}], [{{:"$1", :"$3"}}]}]
        Enum.sort(Registry.select(name, spec))
      end)

      show(:count_select, fn ->
        Registry.count_select(name, [{{:_, :"$1", :_}, [{:==, :"$1", me}], [true]}])
      end)

      show(:unregister, fn ->
        {Registry.unregister_match(name, {:key, 1}, {:value, :"$1", :_}, [{:"=:=", :"$1", 1}]),
         Registry.count(name)}
      end)

      show(:keys, fn -> Enum.sort(Registry.keys(name, me)) end)
    end
  end
end
