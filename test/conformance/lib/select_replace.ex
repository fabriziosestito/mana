defmodule Conf.SelectReplace do
  @moduledoc """
  The forms of a body that `:ets.select_replace/2` accepts. The body must keep
  the key of the object, and the check looks only at the match spec.
  """

  @rows [
    {:k, 1, :z},
    {{:a, 2}, 5, :z},
    {1, 7, :z},
    {1.5, 2, :z},
    {{:a, {:b, 2}}, 1, 2},
    {[1, 2], 1, 1},
    {%{a: 1}, 2, 3},
    {"bin", 2, 3},
    {{}, 1, 1}
  ]

  def go do
    key = {:element, 1, :"$_"}
    row = {:"$1", :"$2", :"$3"}

    for {head, body} <- [
          {row, {{:"$1", 0, 0}}},
          {row, {{key, 0, 0}}},
          {row, {{{:element, 2, :"$_"}, 0, 0}}},
          {row, {{{:element, {:const, 1}, :"$_"}, 0, 0}}},
          {row, {{{:element, 1.0, :"$_"}, 0, 0}}},
          {row, {{{:const, :"$1"}, 0, 0}}},
          {row, {{{:hd, [:"$1"]}, 0, 0}}},
          {row, {:const, {1, 2, 3}}},
          {row, {{:"$1"}}},
          {row, {:"$_"}},
          {row, :"$_"},
          {row, :foo},
          {{:"$1", :"$1", :"$3"}, {{:"$1", 0}}},
          {{:_, :"$2", :"$3"}, {{key, 0}}},
          {{:_, :"$2", :"$3"}, {{:_, 0}}},
          {:"$1", {{{:element, 1, :"$1"}, 0, 0}}},
          {:"$1", {{key, 0, 0}}},
          {:"$1", :"$1"},
          {:_, {{key, 0, 0}}},
          {{1, :"$2", :"$3"}, {:setelement, 2, :"$_", 0}},
          {{1, :"$2", :"$3"}, {:const, {1, 2}}},
          {{1, :"$2", :"$3"}, {{1.0, 0, 0}}}
        ] do
      replace(head, body, 1)
    end

    for {pattern, expression} <- [
          {:k, :k},
          {:k, {:const, :k}},
          {:k, key},
          {{:a, 2}, {{:a, 2}}},
          {{:a, 2}, {:const, {:a, 2}}},
          {{:a, 2}, key},
          {{:a, :"$1"}, {{:a, :"$1"}}},
          {{:a, :"$1"}, {{{:const, :a}, :"$1"}}},
          {{:a, :"$1"}, {:const, {:a, :"$1"}}},
          {{:a, :"$1"}, {{:a, :"$2"}}},
          {{:a, :_}, {{:a, :_}}},
          {{:"$2", :"$1"}, {{:"$2", :"$1"}}},
          {{:a, {:b, 2}}, {{:a, {{:b, 2}}}}},
          {{:a, {:b, 2}}, {{:a, {:const, {:b, 2}}}}},
          {{:a, {:b, 2}}, {{:a, {:b, 2}}}},
          {{:a, {:b, 2}}, {{:a, {:element, 2, {:element, 1, :"$_"}}}}},
          {[1, :"$1"], [1, :"$1"]},
          {[1, :"$1"], [{:const, 1}, :"$1"]},
          {[1, 2], {:const, [1, 2]}},
          {%{a: 1}, %{a: 1}},
          {%{a: 1}, {:const, %{a: 1}}},
          {"bin", "bin"},
          {"bin", {:const, "bin"}},
          {1.5, 1.5},
          {1.5, {:const, 1.5}},
          {{}, {{}}},
          {{}, {:const, {}}},
          {:"$$", :"$$"},
          {:"$_", :"$_"}
        ] do
      replace({pattern, :"$2", :"$3"}, {{expression, 0}}, 1)
    end

    for {pattern, value} <- [
          {:k, :k},
          {:"$1", :"$1"},
          {{:a, 2}, {:a, 2}},
          {[1, 2], [1, 2]},
          {{:a, 2}, {{:a, 2}}},
          {%{a: 1}, %{a: 1}}
        ] do
      replace({pattern, :"$2", :"$3"}, {:const, {value, 0}}, 1)
    end

    replace(row, {{0, {:element, 2, :"$_"}}}, 2)
    replace(row, {{0, :"$2", 1, 2}}, 2)
    replace(row, {{0, {:element, 1, :"$_"}}}, 2)
    replace(row, {{{:element, 1, :"$_"}}}, 2)
  end

  defp replace(head, body, keypos) do
    tab = :ets.new(:t, [:set, keypos: keypos])
    :ets.insert(tab, @rows)

    result =
      try do
        :ets.select_replace(tab, [{head, [], [body]}])
      rescue
        e -> e.__struct__
      end

    IO.inspect({head, body, keypos, result, Enum.sort(:ets.tab2list(tab))}, width: 300)
    :ets.delete(tab)
  end
end
