defmodule StackOverflow do
  @moduledoc """
  Not a `Conf.*` program: the stack of a BEAM process grows, and the stack of a
  native process has a fixed size. `OVERFLOW_PID` names the process that
  recurses without end. No process does if it names none.
  """

  # With two schedulers, the two processes have different home threads.
  def main do
    n = String.to_integer(System.get_env("OVERFLOW_PID"))
    # The next processes take the stacks of these.
    refs = for d <- [1, 100_000], do: elem(spawn_monitor(fn -> sum(d) end), 1)
    for ref <- refs, do: receive(do: ({:DOWN, ^ref, _, _, _} -> :ok))
    pids = for _ <- 1..2, do: spawn(fn -> receive(do: (:go -> recurse())) end)
    IO.puts("before " <> inspect(Enum.at([self() | pids], n)))
    if n == 0, do: recurse()
    if pid = Enum.at(pids, n - 1), do: send(pid, :go)
    Process.sleep(:infinity)
  end

  defp recurse, do: IO.inspect(sum(1_000_000_000))

  defp sum(0), do: 0
  defp sum(n), do: 1 + sum(n - 1)
end
