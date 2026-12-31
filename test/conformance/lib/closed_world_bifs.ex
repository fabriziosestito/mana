defmodule Conf.ClosedWorldBifs do
  @moduledoc """
  Conformance program for BIFs about pids, processes and modules, whose answer
  depends on what the program contains.
  """

  def go do
    big = 2 ** 70

    for n <- [0, 1, 5_000, 2 ** 40, 2 ** 59, big, -1, :a, 1.0] do
      show({:bump, n, catching(fn -> :erlang.bump_reductions(n) end)})
    end

    show({:slices, slices()})

    for term <- [1, ~c"abc", {:a, "b", String.duplicate("x", 200)}, %{a: [1.5, big]}] do
      iovec = :erlang.term_to_iovec(term)
      show(Enum.all?(iovec, &is_binary/1))
      show(IO.iodata_to_binary(iovec) == :erlang.term_to_binary(term))
      show(:erlang.binary_to_term(IO.iodata_to_binary(iovec)) == term)
    end

    pids()
    save_calls()

    for {m, f, a} <- [
          {:erlang, :self, 0},
          {:erlang, :+, 2},
          {:erlang, :spawn, 1},
          {:erlang, :element, 2},
          {:lists, :member, 2},
          {:lists, :map, 2},
          {:ets, :insert, 2},
          {:maps, :get, 2},
          {:nosuch, :a, 1},
          {:erlang, :self, -1},
          {:erlang, :self, 300},
          {:erlang, :self, :a},
          {1, :self, 0},
          {:erlang, "self", 0}
        ] do
      show({m, f, a, catching(fn -> :erlang.is_builtin(m, f, a) end)})
    end

    for module <- [:erlang, :init, :prim_file, :nosuch, Conf.Nosuch, 1, "lists"] do
      show({module, catching(fn -> :code.which(id(module)) end)})
    end

    for module <- [__MODULE__, :lists, Enum], do: show(is_list(:code.which(id(module))))
  end

  # A process that spends its reductions lets another one run.
  defp slices do
    me = self()

    spawn(fn ->
      send(me, :other)
    end)

    wait(1_000_000)
  end

  defp wait(0), do: :never

  defp wait(n) do
    :erlang.bump_reductions(4_000)

    receive do
      message -> message
    after
      0 -> wait(n - 1)
    end
  end

  defp pids do
    me = self()
    show(:erlang.list_to_pid(:erlang.pid_to_list(me)) == me)
    child = spawn(fn -> receive do: ({:ping, from} -> send(from, :pong)) end)
    send(:erlang.list_to_pid(:erlang.pid_to_list(child)), {:ping, me})
    receive do: (:pong -> show(:pong))
    # No process has these numbers.
    show(Process.alive?(:erlang.list_to_pid(~c"<0.268435455.0>")))
    show(:erlang.list_to_pid(~c"<0.99999.0>"))
    show(:erlang.list_to_pid(~c"<00.01.00>") == :erlang.list_to_pid(~c"<0.1.0>"))

    for text <- [
          ~c"<1.2.3>",
          ~c"<0.1>",
          ~c"<0.1.0",
          ~c"<0.1.0> ",
          ~c" <0.1.0>",
          ~c"0.1.0",
          ~c"<0.-1.0>",
          ~c"<0.+1.0>",
          ~c"<a.1.0>",
          ~c"<0..0>",
          ~c"<0.1.0.0>",
          ~c"<0.99999999999999999999.0>",
          [],
          [?<, 300],
          [?< | :a],
          "<0.1.0>",
          :a
        ] do
      show({text, catching(fn -> :erlang.list_to_pid(id(text)) end)})
    end
  end

  defp save_calls do
    me = self()
    child = spawn(fn -> receive do: (:stop -> :ok) end)
    {dead, ref} = spawn_monitor(fn -> :ok end)
    receive do: ({:DOWN, ^ref, _, _, _} -> :ok)

    for {pid, flag, value} <- [
          {me, :save_calls, 10},
          {me, :save_calls, 0},
          {me, :save_calls, 0},
          {child, :save_calls, 10},
          {child, :save_calls, 10_000},
          {child, :save_calls, 10_001},
          {child, :save_calls, -1},
          {child, :save_calls, :a},
          {child, :save_calls, 0},
          {child, :trap_exit, true},
          {me, :trap_exit, true},
          {dead, :save_calls, 1},
          {:a, :save_calls, 1},
          {child, 1, 1}
        ] do
      show({flag, value, catching(fn -> :erlang.process_flag(pid, flag, value) end)})
    end

    for value <- [10, 5, 0, 10_001, -1, 0] do
      show({value, catching(fn -> :erlang.process_flag(:save_calls, value) end)})
    end

    send(child, :stop)
  end

  defp catching(fun) do
    fun.()
  rescue
    error -> error.__struct__
  end

  defp id(x), do: x
  defp show(x), do: IO.inspect(x)
end
