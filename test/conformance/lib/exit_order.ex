defmodule Conf.ExitOrder do
  @moduledoc """
  A question, a link, or a monitor that follows an exit signal finds no
  process, and the name and the tables of the process are free.
  """

  def rep(n, f), do: Enum.map(1..n, fn _ -> f.() end) |> Enum.frequencies()

  def owner(me, name) do
    spawn(fn ->
      Process.register(self(), name)
      :ets.new(name, [:named_table])
      send(me, {:up, self()})
      Process.sleep(:infinity)
    end)
  end

  def up(p), do: receive(do: ({:up, ^p} -> :ok))

  def start_named(name) do
    case GenServer.start(Conf.ExitOrder.Server, name, name: name) do
      {:ok, p} -> {:ok, p}
      {:error, {:already_started, _}} -> :already
      {:error, _} -> :other_error
    end
  end

  def go do
    me = self()

    IO.inspect(
      rep(200, fn ->
        p = owner(me, :own1)
        up(p)
        Process.exit(p, :kill)
        a = Process.alive?(p)

        {a, Process.whereis(:own1), :ets.whereis(:own1),
         :ets.new(:own1, [:named_table]) |> :ets.delete()}
      end),
      label: "alive"
    )

    IO.inspect(
      rep(200, fn ->
        p = owner(me, :own2)
        up(p)
        Process.exit(p, :oops)
        i = Process.info(p)
        {i, Process.whereis(:own2), :ets.new(:own2, [:named_table]) |> :ets.delete()}
      end),
      label: "info"
    )

    IO.inspect(
      rep(200, fn ->
        p = owner(me, :own2)
        up(p)
        Process.exit(p, :oops)
        {Process.info(p, :links), Process.info(p, [:message_queue_len])}
      end),
      label: "info2"
    )

    IO.inspect(
      rep(200, fn ->
        p = owner(me, :own3)
        up(p)
        Process.exit(p, :kill)
        m = Process.monitor(p)
        r = receive(do: ({:DOWN, ^m, _, _, r} -> r))
        {r, Process.whereis(:own3), :ets.new(:own3, [:named_table]) |> :ets.delete()}
      end),
      label: "monitor"
    )

    Process.flag(:trap_exit, true)

    IO.inspect(
      rep(200, fn ->
        p = owner(me, :own4)
        up(p)
        Process.exit(p, :kill)
        Process.link(p)
        r = receive(do: ({:EXIT, ^p, r} -> r))
        {r, Process.whereis(:own4), :ets.new(:own4, [:named_table]) |> :ets.delete()}
      end),
      label: "link"
    )

    IO.inspect(
      rep(100, fn ->
        p = owner(me, :own4)
        up(p)
        Process.link(p)
        m = Process.monitor(p)
        Process.exit(p, :kill)
        Process.link(p)
        m2 = Process.monitor(p)
        a = Process.alive?(p)

        {a,
         receive do
           {:EXIT, ^p, r} -> r
         after
           0 -> :none
         end,
         receive do
           {:DOWN, ^m, _, _, r} -> r
         after
           0 -> :none
         end,
         receive do
           {:DOWN, ^m2, _, _, r} -> r
         after
           0 -> :none
         end}
      end),
      label: "both"
    )

    IO.inspect(
      rep(100, fn ->
        p = owner(me, :own4)
        up(p)
        Process.exit(p, :kill)
        Process.link(p)
        Process.unlink(p)
        a = Process.alive?(p)

        # The message of the link can come before the unlink.
        receive do
          {:EXIT, ^p, _} -> :ok
        after
          0 -> :ok
        end

        {a, p in Process.list()}
      end),
      label: "unlink"
    )

    IO.inspect(
      rep(100, fn ->
        p = owner(me, :own4)
        up(p)
        Process.exit(p, :kill)
        m = Process.monitor(:own4)
        receive(do: ({:DOWN, ^m, _, {n, _}, r} -> {n, r}))
      end),
      label: "named monitor"
    )

    IO.inspect(
      rep(100, fn ->
        p =
          spawn(fn ->
            Process.flag(:trap_exit, true)
            send(me, {:up, self()})
            loop()
          end)

        up(p)
        Process.exit(p, :shutdown)
        a = Process.alive?(p)
        i = Process.info(p, :trap_exit)
        Process.exit(p, :kill)
        {a, i, Process.alive?(p)}
      end),
      label: "trap"
    )

    IO.inspect(
      rep(5, fn ->
        p =
          spawn(fn ->
            send(me, {:up, self()})
            busy(0)
          end)

        up(p)
        a = Process.alive?(p)
        Process.exit(p, :kill)
        {a, Process.alive?(p)}
      end),
      label: "busy"
    )

    IO.inspect(
      rep(50, fn ->
        {:ok, p} = start_named(:srv)
        Process.exit(p, :kill)
        _ = Process.alive?(p)
        {:ok, q} = start_named(:srv)
        GenServer.stop(q)
      end),
      label: "restart"
    )

    # Two processes ask each other, both after an exit signal or not.
    IO.inspect(
      rep(200, fn ->
        f = fn ->
          receive do
            {:peer, q, kill} ->
              if kill, do: Process.exit(q, :kill)
              r = {Process.alive?(q), Process.info(q, :trap_exit)}
              send(me, {:r, self(), r})
              Process.sleep(:infinity)
          end
        end

        [a, b] = [spawn(f), spawn(f)]
        [ma, mb] = [Process.monitor(a), Process.monitor(b)]
        send(a, {:peer, b, true})
        send(b, {:peer, a, true})

        wait = fn p, m ->
          receive do
            {:r, ^p, r} -> r
            {:DOWN, ^m, _, _, r} -> r
          end
        end

        l = Enum.sort([wait.(a, ma), wait.(b, mb)])
        Process.exit(a, :kill)
        Process.exit(b, :kill)
        ok = Enum.all?(l, &(&1 in [:killed, {false, nil}]))
        {ok, Process.alive?(a), Process.alive?(b)}
      end),
      label: "mutual"
    )

    # The asker dies while it waits.
    IO.inspect(
      rep(20, fn ->
        p =
          spawn(fn ->
            send(me, {:up, self()})
            busy(0)
          end)

        up(p)

        asker =
          spawn(fn ->
            Process.exit(p, :kill)
            send(me, {:up, self()})
            Process.alive?(p)
            Process.sleep(:infinity)
          end)

        up(asker)
        Process.exit(asker, :kill)
        {Process.alive?(asker), Process.alive?(p)}
      end),
      label: "asker killed"
    )

    # Waits in a port, a socket, a timer call.
    {:ok, l} = :gen_tcp.listen(0, active: false)

    waits = [
      port: fn -> System.cmd("sleep", ["5"]) end,
      accept: fn -> :gen_tcp.accept(l) end,
      timer: fn -> :timer.sleep(5000) end,
      call: fn -> GenServer.call(me, :never, 5000) end,
      hib: fn -> :proc_lib.hibernate(__MODULE__, :loop, []) end
    ]

    for {n, w} <- waits do
      IO.inspect(
        rep(20, fn ->
          p =
            spawn(fn ->
              send(me, {:up, self()})
              w.()
            end)

          up(p)
          Process.exit(p, :kill)
          {Process.alive?(p), Process.info(p)}
        end),
        label: n
      )
    end
  end

  def loop, do: receive(do: (:x -> loop()))
  def busy(n) when n > 1_000_000_000, do: n
  def busy(n), do: busy(rem(n * 7 + 1, 1_000_003))
end

defmodule Conf.ExitOrder.Server do
  use GenServer

  def init(name) do
    :ets.new(name, [:named_table])
    {:ok, name}
  end
end
