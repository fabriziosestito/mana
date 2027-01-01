defmodule Conf.MapOrder do
  @moduledoc """
  The order of the keys of a map with more than 32 keys. It comes from the hash
  function of the emulator, so another release of OTP can change it. Every other
  program sorts what it shows of a large map.

  The keys are not atoms, pids, references or funs, because an address or an
  index gives those their hash on BEAM.
  """

  def go do
    for map <- maps() do
      :erlang.display(Map.keys(map))
      :erlang.display(Map.values(map))
      :erlang.display(Map.to_list(map))
      :erlang.display(map)
      IO.puts(inspect(map, limit: :infinity))
      :io.format(~c"~p~n~w~n~kp~n", [map, map, map])
      :erlang.display(for {k, _} <- map, do: k)
      :erlang.display(Enum.reduce(map, [], fn {k, _}, acc -> [k | acc] end))
      :erlang.display(Enum.take(map, 3))
      :erlang.display(:maps.fold(fn k, _, acc -> [k | acc] end, [], map))
      :erlang.display(:maps.next(:maps.iterator(map)) |> elem(0))
      :erlang.display(:erlang.term_to_binary(map) |> :erlang.md5())
      :erlang.display(:erlang.term_to_binary(map, [:deterministic]) |> :erlang.md5())
      :erlang.display(:erlang.term_to_binary({[map], 1}, [:deterministic]) |> :erlang.md5())
      small = map |> Map.to_list() |> Enum.take(32) |> Map.new()
      :erlang.display(Map.keys(small))
      callbacks(map)
    end

    long()
  end

  defp maps do
    [
      Map.new(1..33, &{&1, &1}),
      Map.new(-50..50, &{&1, &1}),
      Map.new(1..40, &{"key #{&1}", &1}),
      Map.new(1..40, &{String.duplicate("#{&1}", &1), &1}),
      Map.new(1..40, &{&1 / 4, &1}),
      Map.new(1..40, &{{&1, "x"}, &1}),
      Map.new(1..40, &{{&1, {&1, [&1]}, 2.5}, &1}),
      Map.new(1..40, &{[&1, {&1} | &1], &1}),
      Map.new(1..40, &{~c"list #{&1}", &1}),
      Map.new(1..40, &{[300, &1, [], [&1]], &1}),
      Map.new(1..40, &{&1 * 99_999_999_999_999_999, &1}),
      Map.new(1..40, &{-&1 * 99_999_999_999_999_999_999_999_999_999_999_999_999_999, &1}),
      Map.new(1..40, &{{[], &1 * 99_999_999_999_999_999, {}}, &1}),
      Map.new(CollidingKeys.keys(40), &{&1, :binary.first(&1)}),
      Map.new(CollidingKeys.keys(20) ++ Enum.to_list(1..20), &{&1, 0})
    ]
  end

  # A callback shows the order in which a function visits the keys.
  defp callbacks(map) do
    other = Map.new(Enum.take(map, 5), fn {k, _} -> {k, :other} end)

    for f <- [
          fn note -> :maps.map(fn k, v -> note.(k) && v end, map) end,
          fn note -> :maps.filter(fn k, _ -> note.(k) end, map) end,
          fn note -> :maps.foreach(fn k, _ -> note.(k) end, map) end,
          fn note -> :maps.merge_with(fn k, _, v -> note.(k) && v end, map, other) end,
          fn note -> :maps.merge_with(fn k, v, _ -> note.(k) && v end, other, map) end,
          fn note -> Map.merge(map, other, fn k, _, v -> note.(k) && v end) end
        ] do
      Process.put(:seen, [])
      f.(fn k -> Process.put(:seen, [k | Process.get(:seen)]) && true end)
      :erlang.display(Process.get(:seen))
    end
  end

  # More than one chunk of an iterator.
  defp long do
    map = Map.new(1..3000, &{&1, &1})
    :erlang.display(Map.keys(map))
    :erlang.display(Enum.map(map, &elem(&1, 0)))
    evens = Enum.reduce(1..2999//2, map, &Map.delete(&2, &1))
    :erlang.display(Map.keys(evens))
    :erlang.display(Map.keys(Map.merge(evens, Map.new(1..100, &{&1, 0}))))
  end
end
