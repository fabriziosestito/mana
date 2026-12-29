defmodule Conf.Kills do
  @moduledoc """
  A kill frees the stack of a parked process, and a dead process is reclaimed,
  while the other schedulers collect.
  """

  def go do
    IO.inspect(kill_rounds(60, 0))
    IO.inspect(spawn_many(20_000, 0))
    :ok
  end

  defp kill_rounds(0, acc), do: acc

  defp kill_rounds(n, acc) do
    victims = for _ <- 1..6, do: spawn(fn -> receive do: (:never -> :ok) end)
    refs = for v <- victims, do: Process.monitor(v)
    for v <- victims, do: Process.exit(v, :kill)

    for r <- refs do
      receive do
        {:DOWN, ^r, _, _, reason} -> :killed = reason
      end
    end

    kept = for i <- 1..30_000, do: {i, [i]}
    kill_rounds(n - 1, acc + length(kept))
  end

  defp spawn_many(0, acc), do: acc

  defp spawn_many(n, acc) do
    {_, ref} = spawn_monitor(fn -> exit({:n, [n]}) end)

    receive do
      {:DOWN, ^ref, _, _, {:n, [^n]}} -> spawn_many(n - 1, acc + 1)
    end
  end
end
