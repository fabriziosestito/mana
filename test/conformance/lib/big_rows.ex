defmodule Conf.BigRows do
  @moduledoc """
  Conformance program for large terms in ETS that are replaced and deleted while
  processes still hold them, and for large heaps that shrink again.
  """

  def go do
    table = :ets.new(:rows, [:public])

    for round <- 1..6 do
      row = Enum.map(1..60_000, &(&1 * round))
      :ets.insert(table, {:row, row})
      held = :ets.lookup_element(table, :row, 2)
      :ets.insert(table, {:row, List.duplicate(<<round>>, 50_000)})
      :erlang.garbage_collect()
      :ets.delete(table, :row)
      :erlang.garbage_collect()
      IO.inspect({round, Enum.sum(held), length(held), :ets.info(table, :size)})
    end

    tasks = for i <- 1..8, do: Task.async(fn -> grow(i) end)
    IO.inspect(Task.await_many(tasks, 60_000))
  end

  defp grow(i) do
    map = Map.new(1..20_000, &{&1, {&1, i}})
    sums = for _ <- 1..3, do: map |> Map.values() |> Enum.map(&elem(&1, 0)) |> Enum.sum()
    {i, map_size(map), Enum.uniq(sums)}
  end
end
