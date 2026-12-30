defmodule Conf.Stacks do
  @moduledoc """
  Processes that reuse the stacks of dead ones: after a deep recursion, after a
  kill in a deep recursion, and after a hibernation.
  """

  def go do
    IO.inspect(for d <- [10, 200_000, 10, 5_000, 1, 50_000], do: in_process(fn -> sum(d) end))
    IO.inspect(for n <- 1..400, reduce: 0, do: (acc -> acc + in_process(fn -> sum(n * 20) end)))
    killed(40)
    more_than_kept(600)
    hibernation()
    killed_in_hibernation()
    busy_hibernation(300)
  end

  defp in_process(fun) do
    {_, ref} = spawn_monitor(fn -> exit({:result, fun.()}) end)
    receive do: ({:DOWN, ^ref, _, _, {:result, r}} -> r)
  end

  defp sum(0), do: 0
  defp sum(n), do: 1 + sum(n - 1)

  # The frames of the recursion hold lists, and the receive is at its end.
  defp nest(0, to) do
    send(to, {:deep, self()})
    receive do: (:go -> [])
  end

  defp nest(n, to) do
    l = [n, n + 1]
    rest = nest(n - 1, to)
    [l | rest]
  end

  defp killed(0), do: :ok

  defp killed(n) do
    me = self()
    pids = for i <- 1..4, do: spawn(fn -> send(me, {self(), nest(i * 500, me)}) end)
    for p <- pids, do: receive(do: ({:deep, ^p} -> :ok))
    {dead, live} = Enum.split(pids, 2)

    for p <- dead do
      ref = Process.monitor(p)
      Process.exit(p, :kill)
      receive do: ({:DOWN, ^ref, _, _, :killed} -> :ok)
    end

    # These take the stacks of the dead while the live ones keep theirs.
    1000 = in_process(fn -> length(for i <- 1..1000, do: {i, [i]}) end)
    for p <- live, do: send(p, :go)
    sizes = for p <- live, do: receive(do: ({^p, l} -> {length(l), List.last(l), hd(l)}))
    if n == 1, do: IO.inspect(sizes)
    killed(n - 1)
  end

  defp more_than_kept(n) do
    me = self()

    for round <- 1..3 do
      pids = for i <- 1..n, do: spawn(fn -> receive(do: (:go -> send(me, {self(), sum(i)}))) end)
      for p <- pids, do: send(p, :go)
      sums = for p <- pids, do: receive(do: ({^p, s} -> s))
      IO.inspect({round, Enum.sum(sums)})
    end
  end

  def awake(to, tag) do
    receive do
      :info -> send(to, {tag, Process.info(self(), :message_queue_len)})
      m -> send(to, {tag, m})
    end

    :erlang.hibernate(__MODULE__, :awake, [to, tag])
  end

  defp hibernation do
    me = self()
    pid = spawn(fn -> :erlang.hibernate(__MODULE__, :awake, [me, [:a, 1.5]]) end)

    for m <- [1, {:x, [2]}, :info] do
      Process.sleep(2)
      IO.inspect({Process.info(pid, :status), Process.info(pid, :message_queue_len)})
      send(pid, m)
      IO.inspect(receive do: ({[:a, 1.5], r} -> r))
    end

    # The messages are there before the process hibernates.
    pid = spawn(fn -> receive(do: (:go -> awake(me, :b))) end)
    for m <- [1, 2, :go, 3], do: send(pid, m)
    IO.inspect(for _ <- 1..3, do: receive(do: ({:b, r} -> r)))

    # An exit signal of a linked process is a message.
    pid =
      spawn(fn ->
        Process.flag(:trap_exit, true)
        spawn_link(fn -> receive(do: ({:end, r} -> exit(r))) end) |> then(&send(me, {:link, &1}))
        :erlang.hibernate(__MODULE__, :awake, [me, :c])
      end)

    linked = receive(do: ({:link, p} -> p))
    Process.sleep(2)
    send(linked, {:end, :normal})
    IO.inspect(receive do: ({:c, {:EXIT, ^linked, r}} -> r))
    IO.inspect(Process.alive?(pid))
  end

  defp killed_in_hibernation do
    me = self()

    for wait <- [0, 2], reason <- [:kill, :shutdown] do
      {pid, ref} = spawn_monitor(fn -> :erlang.hibernate(__MODULE__, :awake, [me, :d]) end)
      Process.sleep(wait)
      Process.exit(pid, reason)
      IO.inspect(receive do: ({:DOWN, ^ref, _, _, r} -> r))
    end
  end

  # A message in a race with each hibernation.
  defp busy_hibernation(n) do
    me = self()
    pids = for i <- 1..8, do: spawn(fn -> :erlang.hibernate(__MODULE__, :awake, [me, i]) end)
    for p <- pids, do: spawn(fn -> for i <- 1..n, do: send(p, i) end)

    IO.inspect(
      for i <- 1..8 do
        (for _ <- 1..n, do: receive(do: ({^i, m} -> m))) == Enum.to_list(1..n)
      end
    )

    for p <- pids, do: Process.exit(p, :kill)
    :ok
  end
end
