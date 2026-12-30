defmodule Conf.Alias do
  @moduledoc """
  Conformance program for process aliases: the modes of `Process.alias/1` and
  of the `:alias` option of a monitor, `Process.unalias/1`, and the end of an
  alias in a race with its reply.
  """

  def go do
    plain()
    modes()
    dead_owner()
    races()
    undelivered()
  end

  # The end of an alias drops the messages that the process has not looked at.
  defp undelivered do
    a = Process.alias()
    send(a, 1)
    send(self(), 2)
    send(a, 3)
    IO.inspect({Process.unalias(a), flush()})

    a = Process.alias()
    send(a, 1)
    receive(do: (:none -> :ok), after: (0 -> :ok))
    IO.inspect({Process.unalias(a), flush()})

    a = Process.alias([:reply])
    send(a, 1)
    IO.inspect({Process.unalias(a), Process.unalias(a), flush()})

    # Not the alias of a monitor, so `demonitor` leaves its messages.
    for modes <- [[:reply], [:explicit_unalias]] do
      a = Process.alias(modes)
      send(a, 1)
      send(a, 2)
      IO.inspect({modes, Process.demonitor(a, [:flush]), flush()})
      Process.unalias(a)
    end

    pid = echo()

    for mode <- [:explicit_unalias, :demonitor, :reply_demonitor] do
      ref = Process.monitor(pid, alias: mode)
      send(ref, 1)
      send(ref, 2)
      IO.inspect({mode, Process.demonitor(ref, [:info]), flush()})
      send(ref, 3)
      IO.inspect({mode, Process.demonitor(ref, [:info]), Process.unalias(ref), flush()})
    end

    send(pid, :stop)
  end

  defp plain do
    a = Process.alias()
    send(a, 1)
    send(a, 2)
    IO.inspect(flush())
    IO.inspect(Process.unalias(a))
    IO.inspect(Process.unalias(a))
    send(a, 3)
    IO.inspect(flush())
    IO.inspect(Process.unalias(make_ref()))

    a = Process.alias([:reply])
    send(a, 1)
    send(a, 2)
    IO.inspect(flush())
    IO.inspect(Process.unalias(a))

    a = Process.alias([:explicit_unalias])
    me = self()
    spawn(fn -> send(me, {:other, Process.unalias(a), send(a, {:from, 1})}) end)
    IO.inspect(receive(do: (m -> m)))
    IO.inspect(receive(do: (m -> m)))

    for opts <- [[:foo], :reply, [{:reply, true}]] do
      IO.inspect(badarg(fn -> :erlang.alias(opts) end))
    end

    IO.inspect(badarg(fn -> :erlang.unalias(:x) end))
    IO.inspect(badarg(fn -> :erlang.monitor(:process, self(), alias: :foo) end))
  end

  defp modes do
    for mode <- [:explicit_unalias, :demonitor, :reply_demonitor] do
      pid = echo()
      ref = Process.monitor(pid, alias: mode)
      send(pid, {:reply, ref, [1, 2]})
      send(pid, :stop)
      Process.sleep(20)
      IO.inspect({mode, :replies, for(m <- flush(), do: simple(m, ref))})
      IO.inspect({mode, Process.info(self(), :monitors)})
      send(ref, :late)
      IO.inspect({mode, flush(), Process.unalias(ref)})

      # `demonitor` ends the alias, except an explicit one.
      pid = echo()
      ref = Process.monitor(pid, alias: mode)
      IO.inspect(Process.demonitor(ref))
      send(ref, :late)
      IO.inspect({mode, flush(), Process.unalias(ref)})

      # `unalias` keeps the monitor.
      ref = Process.monitor(pid, alias: mode)
      IO.inspect(Process.unalias(ref))
      send(ref, :late)
      send(pid, :stop)
      IO.inspect(receive(do: (m -> simple(m, ref))))

      ref = Process.monitor(pid, alias: mode)
      IO.inspect(receive(do: (m -> simple(m, ref))))
      send(ref, :late)
      IO.inspect({mode, flush(), Process.unalias(ref)})
    end
  end

  defp dead_owner do
    me = self()

    {pid, ref} =
      spawn_monitor(fn ->
        send(me, {:alias, Process.alias()})
      end)

    a = receive(do: ({:alias, a} -> a))
    receive(do: ({:DOWN, ^ref, _, ^pid, _} -> :ok))
    IO.inspect(send(a, :nobody))
  end

  # A reply and the exit of the replier race with the end of the alias. A
  # `reply_demonitor` alias gives one message, and nothing comes after
  # `unalias` or `demonitor` returns.
  defp races do
    bad =
      for i <- 1..400, reduce: 0 do
        bad ->
          me = self()

          ref =
            spawn(fn ->
              receive(
                do: ({:go, ref} ->
                       spawn(fn -> send(ref, {:late, i}) end)
                       send(ref, {:reply, i}))
              )
            end)
            |> then(fn pid ->
              ref = Process.monitor(pid, alias: :reply_demonitor)
              send(pid, {:go, ref})
              ref
            end)

          first = receive(do: (m -> m))
          Process.sleep(rem(i, 2))
          extra = flush()
          a = Process.alias()
          spawn(fn -> for n <- 1..20, do: send(a, n) end)
          if rem(i, 3) == 0, do: Process.sleep(1)
          Process.unalias(a)
          got = flush()
          prefix = got == Enum.take(Enum.to_list(1..20), length(got))
          late = Process.info(me, :message_queue_len)

          ok =
            match?({k, ^i} when k in [:reply, :late], first) or
              match?({:DOWN, ^ref, _, _, _}, first)

          if ok and extra == [] and prefix and late == {:message_queue_len, 0},
            do: bad,
            else: bad + 1
      end

    IO.inspect({:bad, bad})
  end

  defp echo do
    spawn(fn -> echo_loop() end)
  end

  defp echo_loop do
    receive do
      {:reply, to, messages} ->
        for m <- messages, do: send(to, m)
        echo_loop()

      :stop ->
        :ok
    end
  end

  defp simple({:DOWN, ref, _, _, reason}, ref), do: {:down, reason}
  defp simple(m, _), do: m

  defp flush do
    receive do
      m -> [m | flush()]
    after
      0 -> []
    end
  end

  defp badarg(fun) do
    fun.()
  rescue
    ArgumentError -> :badarg
  end
end
