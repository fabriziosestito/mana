defmodule Conf.Recv do
  @moduledoc """
  Receives that must not end early or late, timers in order, exit signals
  against unlink and demonitor, and hibernate.
  """

  def go do
    clauseless()
    noise()
    busy()
    timers()
    kill_self()
    unlink_race(2000)
    demonitor_race(2000)
    hibernate()
    IO.inspect(spawn_links(3000, 0))
    IO.inspect(Process.info(self(), :message_queue_len))
    :ok
  end

  # A receive without clauses ignores the mailbox.
  defp clauseless do
    send(self(), :early)
    {us, :ok} = :timer.tc(fn -> Process.sleep(30) end)
    IO.inspect({:slept, us >= 30_000 and us < 5_000_000})
    IO.inspect(receive do: (m -> m))
  end

  # Unmatched messages do not extend the timeout.
  defp noise do
    me = self()
    pid = spawn(fn -> make_noise(me) end)
    start = System.monotonic_time(:millisecond)

    r =
      receive do
        :never -> :never
      after
        100 -> :timeout
      end

    Process.exit(pid, :kill)
    IO.inspect({r, System.monotonic_time(:millisecond) - start < 5000})
    drain()
    # The skipped messages are visible again, and the next receive has its own time.
    send(me, :next)
    IO.inspect(receive do: (:next -> :next))
  end

  defp make_noise(to) do
    send(to, :noise)
    Process.sleep(3)
    make_noise(to)
  end

  # Processes that always run do not hold back a deadline or a remote message.
  defp busy do
    me = self()
    pids = for _ <- 1..8, do: spawn(fn -> spin(0) end)

    r =
      receive do
        :never -> :never
      after
        20 -> :fired
      end

    spawn(fn -> send(me, :hello) end)
    IO.inspect({r, receive(do: (:hello -> :hello))})
    Enum.each(pids, &Process.exit(&1, :kill))
  end

  defp spin(n), do: spin(n + 1)

  defp timers do
    for {ms, tag} <- [{30, :c}, {10, :a}, {20, :b}], do: Process.send_after(self(), tag, ms)
    IO.inspect(for _ <- 1..3, do: receive(do: (m when is_atom(m) -> m)))
    at = System.monotonic_time(:millisecond) + 15
    for i <- 1..50, do: :erlang.send_after(at, self(), {:t, i}, abs: true)
    got = for _ <- 1..50, do: receive(do: ({:t, i} -> i))
    IO.inspect(got == Enum.to_list(1..50))
  end

  # The exit signal of a process to itself takes effect before exit/2 returns.
  defp kill_self do
    me = self()

    for reason <- [:kill, :normal, :boom] do
      {pid, ref} =
        spawn_monitor(fn ->
          Process.exit(self(), reason)
          send(me, :survived)
        end)

      IO.inspect(receive do: ({:DOWN, ^ref, :process, ^pid, why} -> why))
    end

    IO.inspect(receive(do: (:survived -> :survived), after: (0 -> :none)))
  end

  # No 'EXIT' message arrives after unlink and a flush.
  defp unlink_race(n) do
    Process.flag(:trap_exit, true)

    for _ <- 1..n do
      pid = spawn_link(fn -> :ok end)
      Process.unlink(pid)

      receive do
        {:EXIT, ^pid, _} -> :ok
      after
        0 -> :ok
      end
    end

    Process.sleep(20)
    IO.inspect({:late_exits, drain()})
    Process.flag(:trap_exit, false)
  end

  defp demonitor_race(n) do
    for _ <- 1..n do
      {_, ref} = spawn_monitor(fn -> :ok end)
      Process.demonitor(ref, [:flush])
    end

    # The death of a process between the monitor and its reply is not lost.
    for _ <- 1..n do
      ref = Process.monitor(spawn(fn -> :ok end))
      receive do: ({:DOWN, ^ref, :process, _, _} -> :ok)
    end

    Process.sleep(20)
    IO.inspect({:late_downs, drain()})
  end

  defp hibernate do
    me = self()

    pid =
      spawn(fn ->
        r = :erlang.hibernate()
        send(me, {r, receive(do: (m -> m))})
      end)

    Process.sleep(5)
    send(pid, :wake)
    IO.inspect(receive do: ({:ok, m} -> m))
  end

  # The arguments are young when the process starts.
  defp spawn_links(0, acc), do: acc

  defp spawn_links(n, acc) do
    ref = make_ref()
    spawn_link(__MODULE__, :reply, [self(), ref, [n, n]])
    [a, _] = receive do: ({^ref, l} -> l)
    spawn_links(n - 1, acc + a)
  end

  def reply(to, ref, l), do: send(to, {ref, l})

  defp drain do
    receive do
      _ -> 1 + drain()
    after
      0 -> 0
    end
  end
end
