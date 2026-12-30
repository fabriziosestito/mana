defmodule Conf.MaxHeap do
  @moduledoc "The flag max_heap_size of a process, of spawn_opt, and of the system."

  def go do
    :logger.set_primary_config(:level, :none)
    values()
    IO.inspect(:erlang.system_info(:max_heap_size))
    grow()
    data()
    links()
    many()
    system()
  end

  defp values do
    sizes = [0, 1, 232, 233, 10_000, -1, :a, 1.0, 2 ** 40, 2 ** 58, 2 ** 59, 2 ** 64]

    maps = [
      %{},
      %{size: 0},
      %{size: 100},
      %{size: 5000},
      %{size: 5000, kill: false},
      %{kill: false},
      %{size: 5000, kill: 1},
      %{size: 5000, error_logger: false, include_shared_binaries: true},
      %{size: 0, kill: false},
      %{size: 5000, include_shared_binaries: 1},
      %{size: -1},
      %{size: 5000, error_logger: :x},
      [size: 1]
    ]

    for value <- sizes ++ maps do
      IO.inspect({value, flag(value), option(value)}, width: 200)
    end

    # An unknown key is no error.
    IO.inspect(option(%{size: 5000, other: 1}))
  end

  defp flag(value) do
    end_of(fn -> exit({Process.flag(:max_heap_size, value), Process.flag(:max_heap_size, 0)}) end)
    |> case do
      {:badarg, _} -> :badarg
      flags -> flags
    end
  end

  defp option(value) do
    end_of([max_heap_size: value], fn -> exit(limit()) end)
  rescue
    ArgumentError -> :badarg
  end

  defp limit do
    {:garbage_collection, items} = Process.info(self(), :garbage_collection)
    items[:max_heap_size]
  end

  defp grow do
    show("grow", [max_heap_size: 10_000], fn -> build(100_000) end)
    show("large", [max_heap_size: 100_000], fn -> build(200_000) end)
    show("small", [max_heap_size: 10_000], fn -> build(1000) end)
    show("no kill", [max_heap_size: %{size: 10_000, kill: false}], fn -> exit(build(100_000)) end)

    show("silent", [max_heap_size: %{size: 10_000, error_logger: false}], fn -> build(100_000) end)

    show("garbage", [max_heap_size: 100_000], fn ->
      for _ <- 1..1000, do: build(1000)
      exit(:done)
    end)

    show("flag", [], fn ->
      Process.flag(:max_heap_size, 10_000)
      build(100_000)
    end)

    show("flag of a large process", [], fn ->
      list = Enum.to_list(1..100_000)
      Process.flag(:max_heap_size, 10_000)
      :erlang.garbage_collect()
      exit(length(list))
    end)

    show("no flag", [max_heap_size: 10_000], fn ->
      Process.flag(:max_heap_size, 0)
      exit(build(100_000))
    end)

    # A kill, not an exception and not a signal that the process can trap.
    show("trap", [max_heap_size: 10_000], fn ->
      Process.flag(:trap_exit, true)

      try do
        build(100_000)
      catch
        _, _ -> IO.puts("caught")
      after
        IO.puts("after")
      end
    end)
  end

  # What belongs to the heap of a process.
  defp data do
    show("dictionary", [max_heap_size: 10_000], fn ->
      for i <- 1..20_000, do: Process.put(i, {i})
      exit(:alive)
    end)

    show("messages", [max_heap_size: 10_000], fn ->
      for i <- 1..10_000, do: send(self(), {i, i})
      :erlang.garbage_collect()
      exit(:alive)
    end)

    show("messages off heap", [max_heap_size: 10_000, message_queue_data: :off_heap], fn ->
      for i <- 1..10_000, do: send(self(), {i, i})
      :erlang.garbage_collect()
      exit(:alive)
    end)

    show("binary", [max_heap_size: 10_000], fn ->
      binary = :binary.copy("x", 1_000_000)
      :erlang.garbage_collect()
      exit(byte_size(binary))
    end)

    size = %{size: 10_000, include_shared_binaries: true}

    show("shared binary", [max_heap_size: size], fn ->
      binary = :binary.copy("x", 1_000_000)
      :erlang.garbage_collect()
      exit(byte_size(binary))
    end)

    show("ets", [max_heap_size: 10_000], fn ->
      tab = :ets.new(:tab, [])
      for i <- 1..20_000, do: :ets.insert(tab, {i, i})
      exit(:ets.info(tab, :size))
    end)

    # A term counts once, however often it is a part of others.
    show("shared", [max_heap_size: 100_000], fn ->
      shared = Enum.reduce(1..60, build_list(100), fn _, t -> {t, t} end)
      :erlang.garbage_collect()
      exit(tuple_size(shared))
    end)
  end

  defp links do
    Process.flag(:trap_exit, true)
    pid = :erlang.spawn_opt(fn -> build(100_000) end, [:link, max_heap_size: 10_000])
    IO.inspect(receive(do: ({:EXIT, ^pid, reason} -> reason)))
    IO.inspect({Process.alive?(pid), Process.info(pid)})

    {:ok, agent} = Agent.start_link(fn -> [] end, spawn_opt: [max_heap_size: 20_000])
    IO.inspect(Agent.update(agent, fn _ -> Enum.to_list(1..100) end))

    IO.inspect(
      try do
        Agent.update(agent, fn _ -> Enum.to_list(1..100_000) end)
      catch
        :exit, {reason, _} -> reason
      end
    )

    IO.inspect(receive(do: ({:EXIT, ^agent, reason} -> reason)))
  end

  # The processes with a limit share the heap of a scheduler with the others.
  defp many do
    1..60
    |> Enum.map(fn i ->
      {size, opts} = Enum.at([{2000, 50_000}, {40_000, 50_000}, {10_000, 0}], rem(i, 3))

      {_, ref} =
        :erlang.spawn_opt(
          fn ->
            kept = build_list(size)
            for _ <- 1..50, do: build(500)
            exit(Enum.sum(kept))
          end,
          [:monitor, max_heap_size: opts]
        )

      ref
    end)
    |> Enum.map(fn ref -> receive(do: ({:DOWN, ^ref, _, _, reason} -> reason)) end)
    |> Enum.frequencies()
    |> IO.inspect()
  end

  defp system do
    before = spawn(fn -> receive(do: ({:get, pid} -> send(pid, limit()))) end)
    IO.inspect(:erlang.system_flag(:max_heap_size, %{size: 50_000, error_logger: false}))
    IO.inspect(:erlang.system_info(:max_heap_size))
    IO.inspect(:erlang.system_info(:garbage_collection)[:max_heap_size])
    show("system", [], fn -> build(200_000) end)
    show("system off", [max_heap_size: 0], fn -> exit(build(200_000)) end)
    show("inherited", [], fn -> exit(limit()) end)
    send(before, {:get, self()})
    IO.inspect(receive(do: (limit -> limit)))
    IO.inspect(limit())
    IO.inspect(:erlang.system_flag(:max_heap_size, 0))
    # The flags of the system stay.
    show("flags", [max_heap_size: 5000], fn -> exit(limit()) end)

    IO.inspect(
      try do
        :erlang.system_flag(:max_heap_size, 5)
      rescue
        ArgumentError -> :badarg
      end
    )
  end

  defp show(label, opts, fun), do: IO.inspect(end_of(opts, fun), label: label)

  defp end_of(opts \\ [], fun) do
    {pid, ref} = :erlang.spawn_opt(fun, [:monitor | opts])
    receive(do: ({:DOWN, ^ref, _, ^pid, reason} -> reason))
  end

  defp build(n), do: length(build_list(n))

  defp build_list(n), do: build_list(n, [])
  defp build_list(0, acc), do: acc
  defp build_list(n, acc), do: build_list(n - 1, [n | acc])
end
