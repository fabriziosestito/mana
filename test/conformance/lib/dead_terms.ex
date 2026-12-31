defmodule Conf.DeadTerms do
  @moduledoc """
  A function that waits in a call does not keep the terms that it no longer
  needs. The heap limit ends a process that does.
  """

  def go do
    limited("body recursion", fn -> sums(300) end)
    limited("comprehension", fn -> for n <- 1..300, do: n |> list() |> length() end)
    limited("map", fn -> Enum.map(1..300, fn n -> length(list(n)) end) end)
    limited("clauses", fn -> clauses(300, :first) end)
    limited("try", fn -> tries(300) end)
    limited("temporary", fn -> temporaries(300) end)
    limited("two steps", fn -> steps(300) end)
    IO.inspect(still_needed(5))
    IO.inspect(in_handler(3))
    IO.inspect(shadowed([1, 2, 3], 4))
    IO.inspect(captured([1, 2, 3]))
    IO.inspect(fallthrough({:c, [1, 2]}, [3]))
    :conf_waits.go()
  end

  defp limited(name, fun) do
    {pid, ref} =
      :erlang.spawn_opt(
        fn -> exit({:done, :erlang.phash2(fun.())}) end,
        [:monitor, max_heap_size: %{size: 300_000, kill: true, error_logger: false}]
      )

    receive do
      {:DOWN, ^ref, :process, ^pid, reason} -> IO.inspect({name, reason})
    end
  end

  defp list(n), do: Enum.to_list(n..(n + 2_000))

  defp sums(0), do: []

  defp sums(n) do
    items = list(n)
    sum = length(items)
    [sum | sums(n - 1)]
  end

  defp clauses(0, _), do: []

  defp clauses(n, kind) do
    items = list(n)

    case kind do
      :first ->
        size = length(items)
        [size | clauses(n - 1, :second)]

      :second ->
        [hd(items) | clauses(n - 1, :first)]

      :never ->
        [items, kind]
    end
  end

  defp tries(0), do: []

  defp tries(n) do
    items = list(n)

    first =
      try do
        hd(items)
      rescue
        ArgumentError -> 0
      end

    [first | tries(n - 1)]
  end

  defp temporaries(0), do: 0
  defp temporaries(n), do: length(list(n)) + length(list(n + 1)) + temporaries(n - 1)

  defp steps(0), do: []

  defp steps(n) do
    a = list(n)
    b = Enum.map(a, &(&1 + 1))
    c = Enum.sum(b)
    d = steps(n - 1)
    [c | d]
  end

  defp still_needed(n) do
    a = [n]
    b = identity([n, n])
    c = identity(a ++ b)
    identity(:x)
    {a, b, c, identity(a)}
  end

  defp in_handler(n) do
    kept = [n, n + 1]
    other = [n + 2]

    try do
      identity(other)
      fail(identity(n))
    rescue
      e in ArgumentError -> {kept, other, e.message}
    after
      identity(kept)
    end
  end

  defp shadowed(list, n) do
    x = identity(list)
    x = identity([n | x])
    y = Enum.map(x, fn i -> i + length(x) end)
    identity(y)
    {x, y}
  end

  defp captured(list) do
    f = fn i -> [i | list] end
    a = f.(1)
    b = identity(a)
    c = Enum.map(b, f)
    {length(c), identity(list), f.(2)}
  end

  defp fallthrough(term, rest) do
    case term do
      {:a, x} when length(x) > 5 -> identity(x)
      {:b, x} -> identity([x | rest])
      {tag, x} -> [identity(tag), identity(x), identity(rest), term]
    end
  end

  defp identity(x), do: :erlang.binary_to_term(:erlang.term_to_binary(x))
  defp fail(n), do: raise(ArgumentError, "failed #{n}")
end
