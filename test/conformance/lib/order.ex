defmodule Conf.Order do
  @moduledoc """
  Term order and equality at the edges: integers against floats, the order of
  map keys, funs, and the exact match of `--`.
  """

  def go do
    for {a, b} <- pairs(), do: show({a < b, a > b, a == b, a === b})

    show([1] -- [1.0])
    show([1.0, 1] -- [1])
    show([{1}] -- [{1.0}])
    show([:a, :b, :a] -- [:a])

    # Every key stays reachable, and integers sort before floats.
    keys = [{1}, {1.0}, 1, 1.0, 2, "x", [1], [1.0], 0.5, {1, 2.0}, {1.0, 2}]
    map = Map.new(keys, &{&1, &1})
    show(map_size(map))
    show(Enum.all?(keys, &(Map.fetch!(map, &1) === &1)))
    show(:maps.to_list(map))
    show(Enum.all?(keys, fn k -> map_size(Map.delete(map, k)) == map_size(map) - 1 end))

    adder = fn x -> fn y -> x + y end end
    show(adder.(1) == adder.(1))
    show(adder.(1) === adder.(1.0))
    show(adder.(1) == adder.(2))
    show((adder.(1) < adder.(2)) != (adder.(2) < adder.(1)))
    funs = for i <- 1..50, do: adder.(i)
    sorted = Enum.sort(funs)
    churn(2000)
    show(sorted == Enum.sort(Enum.reverse(funs)))
    show(%{adder.(1) => :found}[adder.(1)])

    parent = self()
    f = adder.(7)
    spawn(fn -> send(parent, {:fun, f}) end)

    receive do
      {:fun, g} -> show(f == g)
    end

    for x <- [2.5, -2.5, 1.005, 0.5, 5.5675, -5.5674, 0.0, -0.0, 1.1, -1.1, 1.0e20, 2.675, 99.995],
        p <- [0, 1, 2, 5, 15] do
      IO.puts(inspect({Float.round(x, p), Float.ceil(x, p), Float.floor(x, p)}))
    end

    show(not_a_map([1, 2]))
    show(not_a_map(%{}))
    show(not_a_map({:a}))
    :ok
  end

  defp not_a_map(%{} = _m), do: :map
  defp not_a_map(_), do: :other

  defp show(t), do: :erlang.display(t)

  defp churn(0), do: :ok

  defp churn(n) do
    Enum.to_list(1..100)
    churn(n - 1)
  end

  defp pairs do
    [
      {1, 1.0},
      {{1}, {1.0}},
      {2, 1.0},
      {%{1 => 1}, %{1.0 => 1}},
      {%{2 => 1}, %{1.0 => 1}},
      {%{1 => 1}, %{1 => 1.0}},
      {9_007_199_254_740_993, 9_007_199_254_740_992.0},
      {-9_007_199_254_740_993, -9_007_199_254_740_992.0},
      {100_000_000_000_000_000_000_000, 1.0e23},
      {[1], [1.0]},
      {%{0.0 => 1}, %{-0.0 => 1}},
      {-1, 1.0e300},
      {1, -1.0e300}
    ]
  end
end
