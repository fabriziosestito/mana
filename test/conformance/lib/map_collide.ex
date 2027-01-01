defmodule Conf.MapCollide do
  @moduledoc """
  Keys with the same hash in a large map. They share every slot of the tree, so
  they end in one place below its last level.
  """

  def go do
    keys = CollidingKeys.keys(40)
    :erlang.display(length(Enum.uniq(keys)))
    only_colliding(keys)
    mixed(keys)
    shrink(keys)
    merges(keys)
    iterators(keys)
    compare(keys)
  end

  defp only_colliding(keys) do
    built = Map.new(keys, &{&1, :binary.first(&1)})
    put = Enum.reduce(keys, %{}, &Map.put(&2, &1, :binary.first(&1)))

    literal =
      Enum.reduce(Enum.reverse(keys), %{}, fn k, m -> Map.merge(m, %{k => :binary.first(k)}) end)

    :erlang.display({map_size(built), map_size(put), built == put, put === literal})
    :erlang.display(Enum.sum(Map.values(put)))
    :erlang.display(for k <- keys, do: Map.fetch!(put, k))
    other = CollidingKeys.key(1000)
    :erlang.display({Map.get(put, other), is_map_key(put, other), Map.delete(put, other) == put})
    replaced = %{put | hd(keys) => :new}
    :erlang.display({map_size(replaced), replaced[hd(keys)], put[hd(keys)], replaced == put})
    :erlang.display(:erlang.phash2(put) == :erlang.phash2(built))
  end

  # Other keys on the way down to the colliding ones.
  defp mixed(keys) do
    map = Enum.reduce(1..200, Map.new(keys, &{&1, 0}), &Map.put(&2, &1, &1))
    :erlang.display(map_size(map))
    :erlang.display(Enum.all?(keys, &(Map.fetch!(map, &1) == 0)))
    :erlang.display(Enum.sum(Map.values(map)))
    one = Map.new(1..40, &{&1, &1}) |> Map.put(hd(keys), :one)
    two = Map.put(one, List.last(keys), :two)
    :erlang.display({map_size(two), two[hd(keys)], two[List.last(keys)]})
    :erlang.display(Map.delete(two, List.last(keys)) == one)

    :erlang.display(
      Map.delete(two, hd(keys)) == Map.put(Map.delete(one, hd(keys)), List.last(keys), :two)
    )

    key = hd(keys)
    %{1 => x, ^key => y} = two
    :erlang.display({x, y})
  end

  defp shrink(keys) do
    map = Map.new(keys ++ Enum.to_list(1..3), &{&1, 1})

    Enum.reduce(keys, map, fn key, map ->
      map = Map.delete(map, key)
      fresh = Map.new(Map.to_list(map))
      :erlang.display({map_size(map), fresh == map, is_map_key(map, key)})
      map
    end)
  end

  defp merges(keys) do
    {left, right} = Enum.split(keys, 25)
    a = Map.new(left ++ Enum.to_list(1..40), &{&1, :a})
    b = Map.new(right ++ Enum.take(left, 5) ++ Enum.to_list(30..70), &{&1, :b})
    merged = Map.merge(a, b)
    slow = Enum.reduce(b, a, fn {k, v}, m -> Map.put(m, k, v) end)
    :erlang.display({map_size(merged), merged == slow, count(merged)})
    :erlang.display(Map.merge(merged, b) == merged)
    with_both = Map.merge(a, b, fn _k, x, y -> {x, y} end)
    :erlang.display(count(with_both))
    shared(keys)
  end

  # Two updates of one map share the node of the colliding keys.
  defp shared(keys) do
    base = Map.new(Enum.take(keys, 3) ++ Enum.to_list(1..40), &{&1, 0})
    merged = Map.merge(Map.put(base, :x, 1), Map.put(base, :y, 2))
    :erlang.display({map_size(merged), merged == Map.new(Map.to_list(merged))})

    Enum.reduce(1..20, merged, fn key, map ->
      map = Map.delete(map, key)
      :erlang.display({map_size(map), length(Map.keys(map)), Map.get(map, List.last(keys))})
      map
    end)
  end

  # The order of atom keys in a small map depends on the atom table of BEAM.
  defp count(map), do: map |> Map.values() |> Enum.frequencies() |> Enum.sort()

  # A chunk of an iterator has fewer entries than this map.
  defp iterators(keys) do
    map = Map.new(keys ++ Enum.to_list(1..100), &{&1, 1})
    walked = walk(:maps.next(:maps.iterator(map)), [])
    :erlang.display({length(walked), Enum.sort(walked) == Enum.sort(Map.keys(map))})
    :erlang.display(:maps.fold(fn _, v, acc -> v + acc end, 0, map))
  end

  defp walk(:none, acc), do: acc
  defp walk({k, _v, next}, acc), do: walk(:maps.next(next), [k | acc])

  defp compare(keys) do
    [first, second | rest] = keys
    a = Map.new([first | rest], &{&1, 1})
    b = Map.new([second | rest], &{&1, 1})
    :erlang.display({a < b, a > b, a == b, a < Map.put(a, first, 2), a == Map.put(a, first, 1.0)})
  end
end
