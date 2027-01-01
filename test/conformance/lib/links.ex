defmodule Conf.Links do
  @moduledoc """
  Conformance program for links, monitors, and exit signals. It uses exit/1
  reasons, normal exits, and kill. Those are the paths whose reasons match
  BEAM exactly. The stacktrace of an error is empty, so it is not printed.
  """

  def go do
    reasons()
    # trap_exit: the exit/1 reason of a linked child arrives as a message.
    :erlang.process_flag(:trap_exit, true)
    pid = :erlang.spawn_link(fn -> exit(:custom_reason) end)

    receive do
      {:EXIT, ^pid, reason} -> :erlang.display({:trapped, reason})
    end

    # Normal exit of a linked child: a trapping process still sees it.
    pid2 = :erlang.spawn_link(fn -> :ok end)

    receive do
      {:EXIT, ^pid2, reason} -> :erlang.display({:normal_exit, reason})
    end

    # Monitor: DOWN arrives when the child completes.
    {pid3, ref3} = :erlang.spawn_monitor(fn -> :done end)

    receive do
      {:DOWN, ^ref3, :process, ^pid3, reason} -> :erlang.display({:down, reason})
    end

    # A monitor on a dead process: immediate noproc.
    dead = :erlang.spawn(fn -> :gone end)
    wait_dead(dead)
    ref4 = :erlang.monitor(:process, dead)

    receive do
      {:DOWN, ^ref4, :process, ^dead, reason} -> :erlang.display({:noproc_down, reason})
    end

    # demonitor: no DOWN arrives.
    {_pid5, ref5} = :erlang.spawn_monitor(fn -> receive do: (:go -> :ok) end)
    :erlang.demonitor(ref5)

    receive do
      {:DOWN, ^ref5, _, _, _} -> :erlang.display(:should_not_happen)
    after
      50 -> :erlang.display(:demonitor_ok)
    end

    demonitor_options()
    link_and_monitor()

    # exit/2 with kill: the target cannot trap it, and the reason becomes killed.
    {victim, vref} = :erlang.spawn_monitor(fn -> waiter() end)
    :erlang.exit(victim, :kill)

    receive do
      {:DOWN, ^vref, :process, ^victim, reason} -> :erlang.display({:killed, reason})
    end

    # Exit signal cascade: A links B. B dies abnormally. A does not trap, so
    # A dies too. We monitor A to observe it.
    me = self()

    a =
      :erlang.spawn(fn ->
        :erlang.process_flag(:trap_exit, false)
        receive do: (:monitored -> :ok)
        b = :erlang.spawn_link(fn -> exit(:boom) end)
        send(me, {:b_is, b})
        waiter()
      end)

    aref = :erlang.monitor(:process, a)
    send(a, :monitored)

    receive do
      {:b_is, _} -> :ok
    end

    receive do
      {:DOWN, ^aref, :process, ^a, reason} -> :erlang.display({:cascaded, reason})
    end

    # unlink: the death of the child no longer affects us. We stopped trapping.
    :erlang.process_flag(:trap_exit, false)
    safe = :erlang.spawn_link(fn -> receive do: (:die -> exit(:whatever)) end)
    {:links, links} = :erlang.process_info(self(), :links)
    :erlang.display(safe in links)
    :erlang.unlink(safe)
    {:links, links} = :erlang.process_info(self(), :links)
    :erlang.display(safe in links)
    send(safe, :die)

    receive do
    after
      50 -> :erlang.display(:unlink_survived)
    end

    # Short-lived processes race with the link and the monitor. Every round gets
    # its signals, and a process that spawns with a link never reports noproc.
    :erlang.process_flag(:trap_exit, true)
    :erlang.display({:bad_reasons, short_lived(1000, 0)})
  end

  # Each option list runs on a live monitor, and on one whose DOWN message is in
  # the mailbox.
  # The exit signal comes before the 'DOWN' message, in both orders of the calls.
  defp link_and_monitor do
    for reason <- [:normal, :oops, :kill], first <- [:link, :monitor] do
      pid = spawn(fn -> waiter() end)
      if first == :link, do: Process.link(pid)
      ref = Process.monitor(pid)
      if first == :monitor, do: Process.link(pid)
      if reason == :normal, do: send(pid, :never), else: Process.exit(pid, reason)

      signals =
        for _ <- 1..2 do
          receive do
            {:EXIT, ^pid, reason} -> {:EXIT, reason}
            {:DOWN, ^ref, _, _, reason} -> {:DOWN, reason}
          end
        end

      IO.inspect({first, signals})
    end
  end

  defp demonitor_options do
    for opts <- [[], [:info], [:flush], [:flush, :info], [:info, :flush]] do
      {pid, ref} = :erlang.spawn_monitor(fn -> receive do: (:go -> :ok) end)
      :erlang.display({opts, :live, :erlang.demonitor(ref, opts), down?(ref)})
      send(pid, :go)

      {_pid, ref} = :erlang.spawn_monitor(fn -> :ok end)
      wait_message()
      send(self(), :other)
      :erlang.display({opts, :down, :erlang.demonitor(ref, opts), down?(ref)})
      :erlang.display({:again, :erlang.demonitor(ref, opts)})
      receive do: (:other -> :ok)
    end

    ref = :erlang.make_ref()

    for args <- [
          [ref, [:nope]],
          [ref, [:info | :flush]],
          [ref, :info],
          [:not_a_ref, []],
          [:not_a_ref]
        ] do
      result =
        try do
          :erlang.apply(:erlang, :demonitor, args)
        catch
          class, reason -> {class, reason}
        end

      :erlang.display(result)
    end
  end

  defp down?(ref) do
    receive do
      {:DOWN, ^ref, _, _, _} -> true
    after
      0 -> false
    end
  end

  defp short_lived(0, bad), do: bad

  defp short_lived(n, bad) do
    linked = :erlang.spawn_link(fn -> :ok end)
    r1 = receive do: ({:EXIT, ^linked, r} -> r)
    {pid, ref} = :erlang.spawn_monitor(fn -> :ok end)
    r2 = receive do: ({:DOWN, ^ref, :process, ^pid, r} -> r)

    late = :erlang.spawn(fn -> :ok end)
    late_ref = :erlang.monitor(:process, late)
    :erlang.link(late)
    receive do: ({:DOWN, ^late_ref, :process, ^late, _} -> :ok)
    receive do: ({:EXIT, ^late, _} -> :ok)

    short_lived(n - 1, if(r1 == :normal and r2 == :normal, do: bad, else: bad + 1))
  end

  defp waiter do
    receive do
      :never -> :ok
    end
  end

  defp wait_dead(pid) do
    if :erlang.is_process_alive(pid) do
      Process.sleep(1)
      wait_dead(pid)
    end
  end

  defp wait_message do
    if :erlang.process_info(self(), :message_queue_len) == {:message_queue_len, 0} do
      Process.sleep(1)
      wait_message()
    end
  end

  # An error and a throw reach the monitors and the links with a stacktrace.
  defp reasons do
    # The crash reports of BEAM go to stdout.
    :logger.set_primary_config(:level, :none)

    for fun <- [
          fn -> raise "sp" end,
          fn -> throw(:th) end,
          fn -> :erlang.error(:badarg) end,
          fn -> exit(:ex) end
        ] do
      {_, ref} = spawn_monitor(fun)
      IO.inspect(shape(receive do: ({:DOWN, ^ref, _, _, reason} -> reason)))
    end

    Process.flag(:trap_exit, true)
    pid = spawn_link(fn -> raise "linked" end)
    IO.inspect(shape(receive do: ({:EXIT, ^pid, reason} -> reason)))
    Process.flag(:trap_exit, false)
  end

  defp shape({reason, stack}) when is_list(stack), do: {reason, :stack}
  defp shape(reason), do: reason
end
