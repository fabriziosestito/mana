defmodule Conf.DeepCalls do
  @moduledoc """
  Deep recursion that allocates in each call. A collection must not visit the frames
  again that wait for a call, and it must visit the ones that ran since.
  """

  def go do
    IO.inspect(Enum.sum(Enum.map(1..60_000, &work/1)))
    IO.inspect(tree(16) |> sum())
    IO.inspect(updown(400, []) |> :erlang.phash2())
    IO.inspect(caught(2_000) |> length())

    # Processes that wait with deep stacks while others collect.
    parent = self()

    pids =
      for i <- 1..20 do
        spawn(fn -> send(parent, {i, waiting(500, i) |> :erlang.phash2()}) end)
      end

    Enum.sum(Enum.map(1..20_000, &work/1)) |> IO.inspect()
    for pid <- pids, _ <- 1..500, do: send(pid, :go)
    IO.inspect(for i <- 1..20, do: receive(do: ({^i, hash} -> hash)))
  end

  defp work(i), do: Enum.map(1..20, &{&1, i}) |> Enum.map(&elem(&1, 0)) |> Enum.sum()

  defp tree(0), do: {:leaf, [1]}
  defp tree(depth), do: {tree(depth - 1), tree(depth - 1)}

  defp sum({:leaf, [n]}), do: n
  defp sum({left, right}), do: sum(left) + sum(right)

  # Each frame gets new terms after the return of a deep call.
  defp updown(0, acc), do: acc

  defp updown(n, acc) do
    first = deep(n, [n])
    second = Enum.map(first, &{&1, n})
    third = deep(div(n, 2), second)
    work(n)
    updown(n - 1, [{length(first), hd(second), length(third)} | acc])
  end

  defp deep(0, list), do: list
  defp deep(n, list), do: [{n, work(n)} | deep(n - 1, list)]

  defp caught(0), do: throw([])

  defp caught(n) do
    before = {n, Integer.to_string(n)}

    try do
      caught(n - 1)
    catch
      list ->
        work(n)
        rest = [before | list]
        if rem(n, 10) == 0 and n < 2_000, do: throw(rest), else: again(rest, n)
    end
  end

  defp again(list, 2_000), do: list
  defp again(list, _), do: throw(list)

  defp waiting(0, _), do: []

  defp waiting(n, i) do
    here = {n, i, Integer.to_string(n * i)}

    receive do
      :go -> :ok
    end

    rest = waiting(n - 1, i)
    work(n)
    [here | rest]
  end
end
