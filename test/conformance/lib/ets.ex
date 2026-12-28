defmodule Conf.Ets do
  @moduledoc """
  ets match specs: repeated variables, every form of result term, and the
  errors for a bad spec. The rows are enough to collect in the middle of a
  select.
  """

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
    :ok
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
end
