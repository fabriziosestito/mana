defmodule Conf.BadArgs do
  @moduledoc """
  Process BIFs raise badarg for bad arguments, and names work as destinations.
  """

  def go do
    pid = id(self())

    for {name, fun} <- [
          link: fn -> :erlang.link(id(3)) end,
          link_self: fn -> :erlang.link(pid) end,
          unlink: fn -> :erlang.unlink(id(:a)) end,
          exit: fn -> :erlang.exit(id(3), :x) end,
          exit_name: fn -> :erlang.exit(id(:nobody), :x) end,
          monitor: fn -> :erlang.monitor(:process, id(3)) end,
          monitor_type: fn -> :erlang.monitor(id(:bogus), pid) end,
          monitor_name: fn -> :erlang.monitor(:process, {id(3), node()}) end,
          monitor_opts: fn -> :erlang.monitor(:process, id(3), []) end,
          send: fn -> send(id(3), :x) end,
          send_name: fn -> send(id(:nobody), :x) end,
          send_node: fn -> send({id(:nobody), node()}, :x) end,
          send_tuple: fn -> send({id(3), node()}, :x) end,
          send_opts: fn -> :erlang.send(id(:nobody), :x, []) end,
          send_bad_opts: fn -> :erlang.send(pid, :x, [id(:zz)]) end,
          send_good_opts: fn -> :erlang.send(pid, :x, [:noconnect, :nosuspend]) end,
          monitor_bad_opt: fn -> :erlang.monitor(:process, pid, id([{1, 2}])) end,
          monitor_atom_opt: fn -> :erlang.monitor(:process, pid, id([:zz])) end,
          monitor_alias: fn -> :erlang.monitor(:process, pid, id([{:alias, :bogus}])) end,
          spawn_bad_opt: fn -> :erlang.spawn_opt(fn -> :ok end, id([{1, 2}])) end,
          spawn_atom_opt: fn -> :erlang.spawn_opt(fn -> :ok end, id([:zz])) end,
          spawn_priority: fn -> :erlang.spawn_opt(fn -> :ok end, id([{:priority, :zz}])) end,
          spawn_opts: fn ->
            opts = id([{:priority, :high}, {:min_heap_size, 9}])
            is_pid(:erlang.spawn_opt(fn -> :ok end, opts))
          end,
          timer_big: fn -> :erlang.send_after(id(576_460_752_303_423_488), pid, :x) end,
          demonitor: fn -> :erlang.demonitor(id(3)) end,
          node: fn -> node(id(3)) end,
          node_pid: fn -> node(pid) end,
          node_ref: fn -> node(make_ref()) end,
          exported: fn -> :erlang.function_exported(id(1), :a, 1) end,
          exported_name: fn -> :erlang.function_exported(Enum, id(1), 1) end,
          timeout: fn -> wait(id(-1)) end,
          timeout_atom: fn -> wait(id(:soon)) end,
          timeout_big: fn -> wait(id(4_294_967_296)) end,
          timeout_zero: fn -> wait(id(0)) end,
          module_info: fn -> __MODULE__.module_info(id(:nope)) end
        ] do
      IO.inspect({name, try_it(fun)})
    end

    names()
    tags()
    info = apply(id(__MODULE__), :module_info, [])
    IO.inspect(info[:module])
    IO.inspect(Enum.sort(info[:exports]) -- [__info__: 1])
    :ok
  end

  defp tags do
    tag = {:down, [1, "two"]}
    pid = spawn(fn -> receive do: (:stop -> :ok) end)
    ref = :erlang.monitor(:process, pid, tag: tag)
    send(pid, :stop)
    IO.inspect(receive do: ({t, ^ref, :process, ^pid, r} -> {t, r}))
    ref = :erlang.monitor(:process, pid, tag: tag, alias: :demonitor)
    IO.inspect(receive do: ({t, ^ref, :process, ^pid, r} -> {t, r}))
    ref = :erlang.monitor(:process, pid, tag: tag)
    true = :erlang.demonitor(ref, [:flush])
    IO.inspect(receive do: ({_, ^ref, _, _, _} -> :late), after: (0 -> :flushed))
    {_, ref} = :erlang.spawn_opt(fn -> :ok end, monitor: [tag: tag])
    IO.inspect(receive do: ({t, ^ref, :process, _, r} -> {t, r}))
  end

  defp names do
    ref = Process.monitor(:nobody)
    IO.inspect(receive do: ({:DOWN, ^ref, a, b, c} -> {a, b, c}))
    pid = spawn(fn -> receive do: (:stop -> exit(:bye)) end)
    Process.register(pid, :conf_bad_args)
    ref = Process.monitor(:conf_bad_args)
    send({:conf_bad_args, node()}, :stop)
    IO.inspect(receive do: ({:DOWN, ^ref, a, b, c} -> {a, b, c}))
  end

  defp wait(ms) do
    receive do
      :never -> :never
    after
      ms -> :timeout
    end
  end

  defp try_it(fun) do
    fun.()
  catch
    kind, reason -> {kind, reason}
  end

  # Hides the value from the compiler.
  defp id(x) do
    Process.put(:id, x)
    Process.get(:id)
  end
end
