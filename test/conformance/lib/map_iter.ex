defmodule Conf.MapIter do
  @moduledoc """
  Map iterators: every order, every function of the maps module that takes one,
  and the errors for what is not a map or an iterator.
  """

  def go do
    m = %{1 => :a, 2 => :b, 3.0 => :c, "k" => :d, {1, 2} => :e}
    by_value = fn a, b -> inspect(a) <= inspect(b) end

    for order <- [:undefined, :ordered, :reversed, by_value] do
      it = :maps.iterator(m, order)
      :erlang.display(:maps.to_list(it))
      :erlang.display(:maps.fold(fn k, v, acc -> [{k, v} | acc] end, [], it))
      :maps.foreach(fn k, v -> :erlang.display({k, v}) end, it)
      :erlang.display(:maps.from_list(:maps.to_list(it)) == m)
      :erlang.display(:maps.map(fn _k, v -> {v} end, it) == Map.new(m, fn {k, v} -> {k, {v}} end))
      :erlang.display(:maps.filter(fn _k, v -> v != :c end, it) == Map.delete(m, 3.0))
      :erlang.display(:maps.filtermap(fn k, v -> k != 1 and {true, k == v} end, it) |> map_size())
      :erlang.display(:maps.is_iterator_valid(it))
      {k, v, next} = :maps.next(it)
      :erlang.display({k, v, :maps.to_list(next)})
    end

    :erlang.display(:maps.next(:maps.iterator(%{})))
    :erlang.display(:maps.next(:maps.iterator(%{}, :reversed)))
    :erlang.display(:maps.to_list(%{}))
    plain(m)
    large()
    errors(m)
    functions(m)
  end

  defp plain(m) do
    :erlang.display(:maps.to_list(m))
    :erlang.display(:maps.fold(fn k, _v, acc -> [k | acc] end, [], m))
    :erlang.display(:maps.map(fn _k, v -> {v} end, m) |> map_size())
    :erlang.display(:maps.filter(fn k, _v -> is_integer(k) end, m))
    :erlang.display(:maps.foreach(fn _k, _v -> :ok end, m))
  end

  defp large do
    big = Map.new(1..5000, &{&1, &1 * 2})

    for source <- [big, :maps.iterator(big), :maps.iterator(big, :reversed)] do
      :erlang.display(:maps.fold(fn k, v, acc -> acc + k * v end, 0, source))
      :erlang.display(:lists.sort(:maps.to_list(source)) == for(i <- 1..5000, do: {i, i * 2}))
      :erlang.display(:maps.map(fn _k, v -> v + 1 end, source) == Map.new(1..5000, &{&1, &1 * 2 + 1}))
    end

    :erlang.display(hd(:maps.to_list(:maps.iterator(big, :reversed))))
    :erlang.display(Enum.sum(for {k, _} <- big, do: k))
  end

  defp errors(m) do
    f1 = fn x -> x end
    f2 = fn _, _ -> true end
    f3 = fn _, _, _ -> throw(:called) end

    for f <- [
          fn -> :maps.to_list(:x) end,
          fn -> :maps.fold(f3, 0, :x) end,
          fn -> :maps.fold(f1, 0, m) end,
          fn -> :maps.fold(f3, 0, m) end,
          fn -> :maps.foreach(f2, [1]) end,
          fn -> :maps.map(f2, 1) end,
          fn -> :maps.map(f1, m) end,
          fn -> :maps.filter(f2, {1, 2}) end,
          fn -> :maps.filter(fn _, _ -> :maybe end, m) end,
          fn -> :maps.iterator(:x) end,
          fn -> :maps.iterator(m, :sideways) end,
          fn -> :maps.next(:x) end,
          fn -> :maps.next([[:nokey] | m]) end,
          fn -> :maps.next([-1 | m]) end,
          fn -> :maps.is_iterator_valid(:x) end,
          fn -> :maps.is_iterator_valid([[:nokey] | m]) end,
          fn -> :maps.get(1, :x, 0) end,
          fn -> :maps.size(:x) end,
          fn -> map_size(hd([:x])) end,
          fn -> :maps.find(1, :x) end,
          fn -> :maps.from_keys(:x, 0) end,
          fn -> :maps.from_keys([1 | 2], 0) end
        ] do
      :erlang.display(
        try do
          f.()
        catch
          class, reason -> {class, reason}
        end
      )
    end
  end

  defp functions(m) do
    :erlang.display(:maps.from_keys([3, 1, 2, 1], :v))
    :erlang.display(:maps.from_keys([], :v))
    :erlang.display(:maps.size(m))
    :erlang.display(:maps.get(1, m, :default))
    :erlang.display(:maps.get(9, m, :default))
    :erlang.display(:maps.intersect(%{1 => :x, 2 => :y}, %{2 => :z, 3 => :w}))
    :erlang.display(:maps.intersect_with(fn _, a, b -> {a, b} end, %{1 => :x, 2 => :y}, %{2 => :z}))
    :erlang.display(:maps.groups_from_list(&rem(&1, 2), [1, 2, 3, 4]))
    :erlang.display(:maps.groups_from_list(&rem(&1, 2), &(&1 * 10), [1, 2, 3, 4]))
  end
end
