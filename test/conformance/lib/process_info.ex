defmodule Conf.ProcessInfo do
  @moduledoc """
  Conformance program for `Process.info/1,2`, the process flags, the lists of
  processes and names, and the group leader. The targets run on other
  schedulers, so the runtime must ask those for the messages.
  """

  def go do
    values()
    messages()
    many_askers()
    relations()
    stacktraces()
    flags()
    dead()
    lists()
    group_leader()
  end

  defp values do
    me = self()
    pid = spawn(fn -> receive(do: (:stop -> :ok)) end)
    mfa = spawn(__MODULE__, :park, [me, 1])
    receive(do: ({:parked, ^mfa} -> :ok))
    {:ok, agent} = Agent.start_link(fn -> 1 end)

    for {name, pid} <- [me: me, fun: pid, mfa: mfa, agent: agent] do
      IO.inspect({name, Process.info(pid, :priority), Process.info(pid, :trap_exit)})
      IO.inspect({name, Process.info(pid, [:error_handler, :suspending, :async_dist])})
      IO.inspect({name, Process.info(pid, [:message_queue_data, :last_calls, :trace])})
    end

    IO.inspect(Process.info(pid, :initial_call))
    IO.inspect(Process.info(mfa, :initial_call))
    IO.inspect(Process.info(agent, :initial_call))
    IO.inspect(Process.info(pid, :parent) == {:parent, me})
    IO.inspect(Process.info(self(), :status))
    IO.inspect(Process.info(agent, {:dictionary, :"$ancestors"}) == {{:dictionary, :"$ancestors"}, [me]})
    IO.inspect(Process.info(agent, {:dictionary, :none}))
    Process.set_label({:my, "label"})
    IO.inspect(Process.info(self(), :label))
    IO.inspect(Process.info(pid, :label))

    for item <- [
          :memory,
          :reductions,
          :heap_size,
          :total_heap_size,
          :stack_size,
          :min_heap_size,
          :min_bin_vheap_size,
          :catchlevel
        ],
        pid <- [me, pid, agent] do
      {^item, n} = Process.info(pid, item)
      true = is_integer(n) and n >= 0
    end

    {:garbage_collection, gc} = Process.info(self(), :garbage_collection)
    IO.inspect(Keyword.keys(gc))
    IO.inspect(gc[:max_heap_size])

    {:reductions, before} = Process.info(self(), :reductions)
    Enum.reduce(1..20_000, 0, &(&1 + &2))
    {:reductions, later} = Process.info(self(), :reductions)
    IO.inspect(later > before)

    IO.inspect(Keyword.keys(Process.info(self())))
    IO.inspect(Keyword.keys(Process.info(pid)))
    IO.inspect(hd(Keyword.keys(Process.info(Process.whereis(:elixir_config)))))
    send(pid, :stop)
    send(mfa, :stop)
    Agent.stop(agent)
  end

  def park(parent, _) do
    send(parent, {:parked, self()})
    receive(do: (:stop -> :ok))
  end

  defp messages do
    IO.inspect(Process.info(self(), :messages))
    send(self(), {:a, "one"})
    send(self(), [2, 3.0])
    IO.inspect(Process.info(self(), :messages))
    IO.inspect(Process.info(self(), [:messages, :message_queue_len]))
    receive(do: ({:a, _} -> :ok))
    IO.inspect(Process.info(self(), :messages))
    receive(do: ([2, _] -> :ok))

    pids = for _ <- 1..8, do: spawn(__MODULE__, :park, [self(), 1])
    for pid <- pids, do: receive(do: ({:parked, ^pid} -> :ok))

    for {pid, i} <- Enum.with_index(pids) do
      for n <- 1..i//1, do: send(pid, {i, n, String.duplicate("x", n)})
      IO.inspect(Process.info(pid, :messages))
      IO.inspect(Process.info(pid, :message_queue_len))
    end

    for pid <- pids, do: send(pid, :stop)
  end

  # Processes on all schedulers ask each other while messages arrive.
  defp many_askers do
    me = self()
    targets = for _ <- 1..6, do: spawn(__MODULE__, :park, [me, 1])
    for pid <- targets, do: receive(do: ({:parked, ^pid} -> :ok))

    askers =
      for a <- 1..12 do
        spawn(fn ->
          for i <- 1..60, target <- targets do
            send(target, {a, i, [i]})
            {:messages, seen} = Process.info(target, :messages)
            mine = for {^a, n, [n]} <- seen, do: n
            ^mine = Enum.to_list(1..i)
            send(self(), {:noise, i})
            {:message_queue_len, n} = Process.info(target, :message_queue_len)
            true = n >= i
          end

          send(me, {:asked, length(elem(Process.info(self(), :messages), 1))})
        end)
      end

    counts = for _ <- askers, do: receive(do: ({:asked, n} -> n))
    IO.inspect(Enum.uniq(counts))
    IO.inspect(for pid <- targets, do: Process.info(pid, :message_queue_len))
    for pid <- targets, do: send(pid, :stop)
  end

  defp relations do
    me = self()
    pid = spawn_link(fn -> receive(do: (:stop -> :ok)) end)
    name = :conf_process_info
    Process.register(pid, name)
    r1 = Process.monitor(pid)
    r2 = Process.monitor(name)
    {:monitors, monitors} = Process.info(me, :monitors)
    IO.inspect(Enum.sort(monitors) == Enum.sort(process: pid, process: {name, node()}))
    IO.inspect(Process.info(pid, :monitored_by) == {:monitored_by, [me, me]})
    IO.inspect(Process.info(pid, :links) == {:links, [me]})
    IO.inspect(Process.info(pid, :registered_name))
    Process.demonitor(r1)
    IO.inspect(Process.info(me, :monitors) == {:monitors, [process: {name, node()}]})
    Process.demonitor(r2)
    IO.inspect(Process.info(me, :monitors))
    IO.inspect(Process.info(pid, :monitored_by))
    Process.unlink(pid)
    send(pid, :stop)
  end

  # The frames differ from BEAM.
  defp stacktraces do
    {:current_stacktrace, [_info_call | stack]} = Process.info(self(), :current_stacktrace)
    IO.inspect(is_list(stack))
    pid = spawn(__MODULE__, :park, [self(), 1])
    receive(do: ({:parked, ^pid} -> :ok))

    for pid <- [self(), pid] do
      [{:current_stacktrace, [_ | _] = trace}] = Process.info(pid, [:current_stacktrace])

      for {m, f, a, info} <- trace,
          do: true = is_atom(m) and is_atom(f) and is_integer(a) and is_list(info)

      IO.inspect(is_binary(Exception.format_stacktrace(trace)))
    end

    send(pid, :stop)
  end

  defp flags do
    for {flag, value} <- [
          priority: :high,
          priority: :low,
          priority: :normal,
          message_queue_data: :off_heap,
          message_queue_data: :on_heap,
          save_calls: 0,
          sensitive: false,
          error_handler: :error_handler,
          min_heap_size: 233,
          fullsweep_after: 65535,
          max_heap_size: 0,
          priority: :foo,
          message_queue_data: :foo,
          trap_exit: 1,
          foo: 1
        ] do
      IO.inspect({flag, value, badarg(fn -> Process.flag(flag, value) end)})
    end

    pid = spawn_opt(fn -> receive(do: (:stop -> :ok)) end, priority: :high)
    IO.inspect(Process.info(pid, [:priority, :message_queue_data]))
    send(pid, :stop)
  end

  defp spawn_opt(fun, opts), do: :erlang.spawn_opt(fun, opts)

  defp dead do
    {pid, ref} = spawn_monitor(fn -> :ok end)
    receive(do: ({:DOWN, ^ref, _, _, _} -> :ok))
    IO.inspect(Process.info(pid))
    IO.inspect(Process.info(pid, :messages))
    IO.inspect(Process.info(pid, [:message_queue_len, :status]))
    IO.inspect(Process.info(pid, {:dictionary, :a}))
    IO.inspect(badarg(fn -> Process.info(pid, :foo) end))
    IO.inspect(badarg(fn -> Process.info(pid, {:foo, :a}) end))
    IO.inspect(badarg(fn -> :erlang.process_info(:foo) end))
  end

  defp lists do
    me = self()
    pid = spawn(fn -> receive(do: (:stop -> :ok)) end)
    IO.inspect({me in Process.list(), pid in Process.list()})
    IO.inspect(:conf_listed in Process.registered())
    Process.register(pid, :conf_listed)
    IO.inspect(:conf_listed in Process.registered())
    ref = Process.monitor(pid)
    send(pid, :stop)
    receive(do: ({:DOWN, ^ref, _, _, _} -> :ok))
    IO.inspect({pid in Process.list(), :conf_listed in Process.registered()})
  end

  defp group_leader do
    leader = Process.group_leader()
    IO.inspect(is_pid(leader))
    IO.inspect(Process.info(self(), :group_leader) == {:group_leader, leader})
    IO.puts(leader, "to the leader")
    IO.write(leader, ["é", ?\n])

    {:ok, device} = StringIO.open("")
    IO.inspect(Process.group_leader(self(), device))
    IO.puts("captured")
    IO.inspect({:captured, 1})
    me = self()

    spawn(fn ->
      IO.write("by a child é")
      send(me, Process.group_leader() == device)
    end)

    inherited = receive(do: (v -> v))
    Process.group_leader(self(), leader)
    IO.inspect(inherited)
    IO.inspect(StringIO.contents(device))
    StringIO.close(device)

    pid = spawn(fn -> receive(do: (:go -> IO.puts("x"))) end)
    ref = Process.monitor(pid)
    IO.inspect(Process.group_leader(pid, device))
    IO.inspect(badarg(fn -> Process.group_leader(self(), :foo) end))
    Process.exit(pid, :kill)
    receive(do: ({:DOWN, ^ref, _, _, _} -> :ok))
    IO.inspect(badarg(fn -> Process.group_leader(pid, leader) end))
  end

  defp badarg(fun) do
    fun.()
  rescue
    ArgumentError -> :badarg
  end
end
