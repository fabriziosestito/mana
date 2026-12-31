defmodule Conf.Dictionary do
  @moduledoc """
  The process dictionary with few and with many keys of every type, while the
  collector moves the keys. The order of `get/0` and `get_keys/0` is not defined,
  so the output is sorted.
  """

  # The process that calls `go/0` has entries of its own.
  def go do
    {_, ref} = spawn_monitor(&all/0)
    IO.inspect(receive do: ({:DOWN, ^ref, _, _, reason} -> reason))
  end

  defp all do
    exact_keys(0)
    exact_keys(50)
    IO.inspect({:model, Enum.sum(for seed <- 1..6, do: model(seed, 4_000))})
    grow_and_shrink()
    same_hash()
    other_process()
  end

  defp put(k, v), do: :erlang.put(k, v)

  # Pairs of keys that are equal with == but not with =:=, among `n` others.
  defp exact_keys(n) do
    :erlang.erase()
    for i <- 1..n//1, do: put({:other, i}, i)
    keys = [1, 1.0, 0.0, -0.0, [1], [1.0], {1, 2}, {1, 2.0}, %{a: 1}, %{a: 1.0}]
    big = 1 <<< 70
    keys = keys ++ [big, -big, big * 1.0, "", [], {}, %{}, "bin", ~c"bin", :bin, nil, self()]
    for {k, i} <- Enum.with_index(keys), do: :undefined = put(k, i)
    for {k, i} <- Enum.with_index(keys), do: ^i = put(k, {:new, i})

    # The same terms, built again.
    again = keys |> :erlang.term_to_binary() |> :erlang.binary_to_term()
    churn(200)
    IO.inspect(for k <- again, do: :erlang.get(k))
    sub = :binary.part("a long binary with bin in it, so that this is a view", 19, 3)
    IO.inspect({:erlang.get(sub), :erlang.get(2), :erlang.get(2.0), :erlang.get([1 | 2])})
    IO.inspect(Enum.sort(:erlang.get_keys({:new, 3})))
    IO.inspect(length(:erlang.get_keys()) == length(keys) + n)
    IO.inspect(for k <- again, do: {:erlang.erase(k), :erlang.erase(k)})
    IO.inspect(length(:erlang.erase()) == n)
    IO.inspect({:erlang.get(), :erlang.get_keys(), :erlang.erase()})
  end

  defp big <<< n, do: Bitwise.bsl(big, n)

  # Random calls, compared with a map. Returns the number of differences.
  defp model(seed, n) do
    :erlang.erase()
    :rand.seed(:exsss, {seed, 2, 3})
    range = Enum.at([4, 10, 40, 500, 3000, 100_000], seed - 1)

    {map, bad} =
      Enum.reduce(1..n, {%{}, 0}, fn i, acc -> step(i, key(:rand.uniform(range)), acc) end)

    :erlang.erase(:rand_seed)
    all = Enum.sort(:erlang.get()) == Enum.sort(Map.to_list(map))
    keys = Enum.sort(:erlang.get_keys()) == Enum.sort(Map.keys(map))
    IO.inspect({seed, map_size(map), all, keys, Enum.sort(:erlang.erase()) == Enum.sort(map)})
    bad
  end

  defp step(i, k, {map, bad}) do
    old = Map.get(map, k, :undefined)

    {got, map} =
      case :rand.uniform(10) do
        r when r <= 5 -> {put(k, {i, [i]}), Map.put(map, k, {i, [i]})}
        r when r <= 8 -> {:erlang.erase(k), Map.delete(map, k)}
        _ -> {:erlang.get(k), map}
      end

    {map, if(got === old, do: bad, else: bad + 1)}
  end

  defp key(n) do
    case rem(n, 8) do
      0 -> n
      1 -> n * 1.0
      2 -> {:k, n}
      3 -> [n, "tail"]
      4 -> Integer.to_string(n)
      5 -> %{n => [n]}
      6 -> n * 100_000_000_000_000_000_000
      7 -> {n, {n, [n | n]}}
    end
  end

  defp grow_and_shrink do
    for round <- 1..3 do
      for i <- 1..3000, do: put({round, i}, i)
      churn(300)
      for i <- 1..3000, rem(i, 100) != 0, do: ^i = :erlang.erase({round, i})
      IO.inspect({round, length(:erlang.get()), :erlang.get({round, 700}), :erlang.get({round, 7})})
    end

    IO.inspect(:erlang.erase() |> Enum.map(&elem(&1, 1)) |> Enum.sum())
  end

  # The closures of one fun differ only in what they hold.
  defp same_hash do
    funs = for i <- 1..100, do: fn -> i end
    refs = for _ <- 1..100, do: make_ref()
    for f <- funs, do: put(f, f.())
    for {r, i} <- Enum.with_index(refs), do: put(r, i)
    churn(100)
    IO.inspect(Enum.all?(funs, &(:erlang.get(&1) == &1.())))
    for f <- Enum.take_every(funs, 3), do: :erlang.erase(f)
    IO.inspect(for f <- funs, v = :erlang.get(f), is_integer(v), reduce: 0, do: (a -> a + v))
    IO.inspect(for r <- refs, reduce: 0, do: (a -> a + :erlang.erase(r)))
    :erlang.erase()
  end

  defp other_process do
    me = self()

    pid =
      spawn(fn ->
        for i <- 1..100, do: put({:key, i}, [i])
        send(me, :ready)
        receive do: (:stop -> :ok)
      end)

    receive do: (:ready -> :ok)
    {:dictionary, d} = Process.info(pid, :dictionary)
    IO.inspect(Enum.sort(d) == for(i <- 1..100, do: {{:key, i}, [i]}))
    IO.inspect(Process.info(pid, {:dictionary, {:key, 77}}))
    IO.inspect(Process.info(pid, {:dictionary, {:key, 77.0}}))
    send(pid, :stop)
  end

  defp churn(0), do: :ok

  defp churn(n) do
    _ = Enum.map(1..50, &{&1, [&1]})
    churn(n - 1)
  end
end
