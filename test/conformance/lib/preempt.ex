defmodule Conf.Preempt do
  @moduledoc """
  Loops that allocate nothing still give way to other processes, and their
  arguments survive the collections that happen meanwhile.
  """

  def go do
    parent = self()

    pid = spawn(fn -> send(parent, :ran) end)
    :erlang.display(poll(pid, {:kept, "arg"}, [1, 2.5]))
    :erlang.display(got(:ran))

    churner = spawn(fn -> churn(parent, 300) end)
    :erlang.display(ping(churner, {:kept, Integer.to_string(7)}, 0))
    :erlang.display(got(:churned))

    :erlang.display(count(3_000_000, 0))
    :erlang.display(even?(100_001))
    :ok
  end

  defp poll(pid, a, b) do
    if Process.alive?(pid), do: poll(pid, a, b), else: {a, b}
  end

  # Two functions that call each other.
  defp ping(pid, a, n), do: if(Process.alive?(pid), do: pong(pid, a, n), else: {a, n})
  defp pong(pid, a, n), do: ping(pid, a, n)

  defp count(0, acc), do: acc
  defp count(n, acc), do: count(n - 1, acc + 1)

  defp even?(0), do: true
  defp even?(n), do: odd?(n - 1)
  defp odd?(0), do: false
  defp odd?(n), do: even?(n - 1)

  defp churn(parent, 0), do: send(parent, :churned)

  defp churn(parent, n) do
    Enum.map(1..500, &{&1, n})
    churn(parent, n - 1)
  end

  defp got(msg) do
    receive do
      ^msg -> msg
    after
      5000 -> :timeout
    end
  end
end
