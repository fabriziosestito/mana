defmodule Conf.TimerServer do
  @moduledoc """
  The functions of `timer`, which run on its server: one shot and interval
  timers, their cancellation, and the arithmetic of time values. Then
  `read_timer` and `spawn_monitor/3`.
  """

  def go do
    arithmetic()
    measure()
    one_shot()
    intervals()
    kills()
    bad_arguments()
    read_timer()
    :ok
  end

  def notify(to, message), do: send(to, message)

  defp show(label, f) do
    result =
      try do
        f.()
      catch
        kind, reason -> {kind, reason}
      end

    :erlang.display({label, result})
  end

  defp next(ms \\ 5000) do
    receive do
      message -> message
    after
      ms -> :nothing
    end
  end

  defp arithmetic do
    show(:seconds, fn -> :timer.seconds(3) end)
    show(:minutes, fn -> :timer.minutes(2) end)
    show(:hours, fn -> :timer.hours(1) end)
    show(:hms, fn -> :timer.hms(1, 2, 3) end)
    show(:now_diff, fn -> :timer.now_diff({1, 2, 3}, {1, 1, 4}) end)
    show(:now_diff, fn -> :timer.now_diff({1, 2, 3}, {2, 0, 0}) end)
    show(:start, fn -> :timer.start() end)
  end

  defp measure do
    show(:tc, fn ->
      {us, value} = :timer.tc(fn -> :timer.sleep(20) end)
      {us >= 20_000 and us < 2_000_000, value}
    end)

    show(:tc, fn -> elem(:timer.tc(fn a, b -> a + b end, [1, 2]), 1) end)
    show(:tc, fn -> elem(:timer.tc(fn -> :unit end, :millisecond), 1) end)
    show(:tc, fn -> elem(:timer.tc(Enum, :sum, [[1, 2, 3]]), 1) end)
    show(:tc, fn -> elem(:timer.tc(fn a -> a end, [:x], :second), 1) end)
    show(:tc, fn -> elem(:timer.tc(Enum, :max, [[1, 2, 3]], :nanosecond), 1) end)
    show(:tc, fn -> :timer.tc(fn -> throw(:in_tc) end) end)
  end

  defp one_shot do
    me = self()
    Process.register(me, :conf_timer_owner)

    show(:send_after, fn -> {elem(:timer.send_after(5, :one), 0), next()} end)
    show(:send_after, fn -> {elem(:timer.send_after(0, me, :now), 0), next()} end)
    show(:send_after, fn -> {elem(:timer.send_after(5, :conf_timer_owner, :named), 0), next()} end)
    show(:apply_after, fn -> elem(:timer.apply_after(5, __MODULE__, :notify, [me, :mfa]), 0) end)
    show(:apply_after, &next/0)
    show(:apply_after, fn -> elem(:timer.apply_after(5, fn -> send(me, :fun) end), 0) end)
    show(:apply_after, &next/0)
    show(:apply_after, fn -> elem(:timer.apply_after(5, &send(me, &1), [:fun_args]), 0) end)
    show(:apply_after, &next/0)

    for start <- [
          fn -> :timer.send_after(60, :never) end,
          fn -> :timer.apply_after(60, __MODULE__, :notify, [me, :never]) end,
          fn -> :timer.send_after(60, :conf_timer_owner, :never) end
        ] do
      {:ok, ref} = start.()
      show(:cancel, fn -> {:timer.cancel(ref), next(120)} end)
      show(:cancel, fn -> :timer.cancel(ref) end)
    end

    # The timers fire in the order of their times.
    for i <- [40, 20, 60], do: {:ok, _} = :timer.send_after(i, i)
    show(:order, fn -> {next(), next(), next()} end)
  end

  defp intervals do
    me = self()
    {:ok, ref} = :timer.send_interval(5, :tick)
    show(:send_interval, fn -> {next(), next(), next()} end)
    show(:cancel, fn -> :timer.cancel(ref) end)
    drain()
    show(:cancelled, fn -> next(40) end)

    {:ok, ref} = :timer.apply_interval(5, __MODULE__, :notify, [me, :applied])
    show(:apply_interval, fn -> {next(), next(), next()} end)
    show(:cancel, fn -> :timer.cancel(ref) end)
    drain()

    {:ok, ref} = :timer.apply_repeatedly(5, __MODULE__, :notify, [me, :repeated])
    show(:apply_repeatedly, fn -> {next(), next(), next()} end)
    show(:cancel, fn -> :timer.cancel(ref) end)
    drain()

    # An interval ends with the process that gets its messages.
    {pid, monitor} =
      spawn_monitor(fn ->
        {:ok, _} = :timer.send_interval(5, :tick)
        receive(do: (:tick -> receive(do: (:tick -> :ok))))
      end)

    receive(do: ({:DOWN, ^monitor, :process, ^pid, reason} -> :erlang.display(reason)))
    show(:server, fn -> is_pid(Process.whereis(:timer_server)) end)
  end

  defp drain do
    Process.sleep(20)
    drain_queue()
  end

  defp drain_queue do
    receive do
      _ -> drain_queue()
    after
      0 -> :ok
    end
  end

  defp kills do
    for start <- [
          &:timer.kill_after(5, &1),
          &:timer.exit_after(5, &1, :told_to),
          &:timer.exit_after(5, &1, :normal)
        ] do
      {pid, monitor} = spawn_monitor(fn -> next(300) end)
      {:ok, _} = start.(pid)
      receive(do: ({:DOWN, ^monitor, :process, ^pid, reason} -> :erlang.display(reason)))
    end

    show(:self, fn ->
      Process.flag(:trap_exit, true)
      {:ok, _} = :timer.exit_after(5, :myself)
      {:EXIT, _, reason} = next()
      Process.flag(:trap_exit, false)
      reason
    end)
  end

  defp bad_arguments do
    show(:bad, fn -> :timer.send_after(-1, :x) end)
    show(:bad, fn -> :timer.send_after(:soon, :x) end)
    show(:bad, fn -> :timer.apply_after(1, "m", :f, []) end)
    show(:bad, fn -> :timer.send_interval(-1, :x) end)
    show(:bad, fn -> :timer.apply_interval(1, :m, :f, :args) end)
    show(:bad, fn -> :timer.cancel(:nothing) end)
    show(:bad, fn -> :timer.cancel(make_ref()) end)
    show(:unknown, fn -> :timer.cancel({:once, make_ref()}) end)
  end

  defp read_timer do
    ref = Process.send_after(self(), :late, 10_000)

    show(:read, fn ->
      left = Process.read_timer(ref)
      left > 5_000 and left <= 10_000
    end)

    show(:read, fn ->
      :ok = :erlang.read_timer(ref, async: true)
      {:read_timer, ^ref, left} = next()
      left > 5_000 and left <= 10_000
    end)

    show(:read, fn -> is_integer(:erlang.read_timer(ref, [])) end)
    show(:cancel, fn -> is_integer(Process.cancel_timer(ref)) end)
    show(:read, fn -> Process.read_timer(ref) end)
    show(:read, fn -> Process.read_timer(make_ref()) end)
    show(:read, fn -> :erlang.read_timer(:x) end)
    show(:read, fn -> :erlang.read_timer(ref, :x) end)
    show(:read, fn -> :erlang.read_timer(ref, info: true) end)
    done = Process.send_after(self(), :done, 1)
    show(:read, fn -> {next(), Process.read_timer(done)} end)
    show(:monitor, fn -> spawn_monitored() end)
  end

  defp spawn_monitored do
    {pid, monitor} = :erlang.spawn_monitor(__MODULE__, :notify, [self(), :spawned])
    message = next()
    receive(do: ({:DOWN, ^monitor, :process, ^pid, reason} -> {message, reason}))
  end
end
