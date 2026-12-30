defmodule Conf.Awaits do
  @moduledoc """
  Receives that wait for one reference, which can start behind the messages that
  are older than the reference: with messages that leave the mailbox before the
  receive, with several references, with aliases, monitors and timers.
  """

  use GenServer

  def init(x), do: {:ok, x}
  def handle_call({:add, n}, _, s), do: {:reply, s + n, s + n}
  def handle_call(:slow, _, s), do: {:noreply, s}
  def handle_call(:end, _, s), do: {:stop, {:shutdown, :bye}, s}

  def go do
    calls()
    removed_before()
    several(20)
    out_of_order()
    old_reference()
    other_clauses()
    timeouts()
    monitors()
    aliases()
    timers()
    collected()
    model()
    IO.inspect(drain())
  end

  defp noise(range), do: for(i <- range, do: send(self(), {:noise, i}))

  defp drain do
    receive do
      m -> [m | drain()]
    after
      0 -> []
    end
  end

  defp await(ref) do
    receive do
      {^ref, v} -> v
      {:DOWN, ^ref, _, _, reason} -> {:down, reason}
    after
      2000 -> :lost
    end
  end

  # Finds a message only if a receive looks at all of them.
  defp poll(ref) do
    receive do
      {^ref, v} -> v
    after
      0 -> :none
    end
  end

  defp calls do
    {:ok, pid} = GenServer.start(__MODULE__, 0)
    noise(1..50)
    IO.inspect(for n <- 1..20, do: GenServer.call(pid, {:add, n}))
    IO.inspect(catch_exit(fn -> GenServer.call(pid, :slow, 10) end))
    noise(51..60)
    IO.inspect(GenServer.call(pid, {:add, 5}))
    IO.inspect(catch_exit(fn -> GenServer.call(pid, :end) end))
    IO.inspect(catch_exit(fn -> GenServer.call(pid, :end) end))
    IO.inspect(Task.await(Task.async(fn -> 7 end)))
    IO.inspect(Task.await_many(for i <- 1..12, do: Task.async(fn -> i * i end)))
    IO.inspect(drain() == for(i <- 1..60, do: {:noise, i}))
  end

  defp catch_exit(f) do
    f.()
  catch
    :exit, {reason, _} -> {:exit, reason}
  end

  # The older messages leave between the reference and the receive.
  defp removed_before do
    for taken <- [[1], [5], [1, 2, 3, 4, 5], [5, 4, 3, 2, 1], [3, 1]] do
      noise(1..5)
      ref = make_ref()
      send(self(), {ref, :first})
      noise(6..8)
      send(self(), {ref, :second})
      for i <- taken, do: receive(do: ({:noise, ^i} -> :ok))
      a = await(ref)
      receive do: ({:noise, 7} -> :ok)
      b = await(ref)
      IO.inspect({a, b, poll(ref), drain()})
    end

    # All of them, and new ones after.
    noise(1..5)
    ref = make_ref()
    drain()
    noise(1..3)
    send(self(), {ref, 1})
    IO.inspect({await(ref), drain()})
  end

  # More live references than the runtime has marks for.
  defp several(n) do
    refs =
      for i <- 1..n do
        noise(i..i)
        ref = make_ref()
        send(self(), {ref, i})
        ref
      end

    odd = Enum.take_every(refs, 2)
    IO.inspect(for r <- Enum.reverse(odd), do: await(r))
    IO.inspect(for r <- refs -- odd, do: await(r))
    IO.inspect({Enum.map(refs, &poll/1) |> Enum.uniq(), length(drain())})
  end

  defp out_of_order do
    noise(1..3)
    [a, b, c] = for _ <- 1..3, do: make_ref()
    for r <- [c, a, b, c], do: send(self(), {r, r == c})
    IO.inspect({await(b), await(a), await(c), await(c), poll(a), poll(c)})
    IO.inspect(drain())
  end

  # The reference is older than every message, or comes from another process.
  defp old_reference do
    ref = make_ref()
    noise(1..3)
    send(self(), {ref, :old})
    noise(4..6)
    IO.inspect(await(ref))
    me = self()

    spawn(fn ->
      r = make_ref()
      send(me, {r, 1})
      send(me, {:ref, r})
    end)

    r = receive(do: ({:ref, r} -> r))
    noise(7..8)
    IO.inspect(await(r))
    IO.inspect(length(drain()))
  end

  # Receives that must look at the old messages.
  defp other_clauses do
    noise(1..2)
    send(self(), :stop)
    ref = make_ref()
    send(self(), {ref, 1})

    IO.inspect(
      receive do
        {^ref, v} -> v
        :stop -> :stop
      end
    )

    noise(3..3)

    IO.inspect(
      receive do
        {r, v} when r == ref or v == 2 -> v
      end
    )

    IO.inspect(
      receive do
        {r, v} when r != ref -> v
      end
    )

    other = make_ref()
    send(self(), {other, 2})

    IO.inspect(
      receive do
        {^other, v} -> v
        {^ref, v} -> {:ref, v}
      end
    )

    # The key is not a reference.
    [a, b] = [:noise, {ref, 1}]
    IO.inspect(receive do: ({^a, v} -> v))
    send(self(), b)
    IO.inspect(receive do: ({^ref, 1} = m when m == b -> m == b))
    send(self(), {:pair, ref, ref})
    IO.inspect(receive do: ({:pair, ^ref, r} when r == ref -> :pair))
    send(self(), [[ref | :deep], %{a: ref}])
    IO.inspect(receive do: ([[^ref | x], %{a: ^ref}] -> x))
    send(self(), ref)
    IO.inspect(receive do: (^ref -> :itself))
    IO.inspect(drain() == [{other, 2}])
  end

  defp timeouts do
    noise(1..4)
    ref = make_ref()
    IO.inspect(poll(ref))
    me = self()

    spawn(fn ->
      Process.sleep(5)
      send(me, {:noise, 5})
      send(me, {ref, :late})
    end)

    IO.inspect(await(ref))

    IO.inspect(
      receive do
        {^ref, v} -> v
      after
        5 -> :timeout
      end
    )

    # The next receive sees the skipped messages.
    IO.inspect(for _ <- 1..5, do: receive(do: ({:noise, i} -> i)))
  end

  defp monitors do
    noise(1..3)
    {_, a} = spawn_monitor(fn -> exit(:a) end)
    b = Process.monitor(spawn(fn -> exit(:b) end))
    c = Process.monitor(:no_such_name)
    pid = spawn(fn -> receive(do: (:go -> exit(:d))) end)
    d = :erlang.monitor(:process, pid, tag: {:tagged, 1})
    send(pid, :go)
    IO.inspect(for r <- [c, a], do: await(r))
    IO.inspect(receive do: ({{:tagged, 1}, ^d, _, _, r} -> r))
    IO.inspect(match?({:down, r} when r in [:b, :noproc], await(b)))

    # A flush removes the message of the monitor and no other one.
    {pid, e} = spawn_monitor(fn -> exit(:e) end)
    f = Process.monitor(pid)
    Process.sleep(5)
    noise(4..5)
    IO.inspect({Process.demonitor(e, [:flush]), Process.demonitor(e, [:flush, :info])})
    IO.inspect(elem(await(f), 0))
    IO.inspect(drain())
  end

  defp aliases do
    noise(1..3)
    a = Process.alias()
    send(a, {a, 1})
    send(a, {a, 2})
    IO.inspect({await(a), Process.unalias(a), poll(a)})

    # `unalias` drops what the process has not looked at.
    a = Process.alias()
    noise(4..4)
    send(a, {a, 1})
    IO.inspect({Process.unalias(a), poll(a)})
    pid = spawn(fn -> receive(do: ({:to, r} -> send(r, {r, :reply}))) end)
    r = Process.monitor(pid, alias: :reply_demonitor)
    noise(5..5)
    send(pid, {:to, r})
    IO.inspect({await(r), poll(r), drain()})
  end

  defp timers do
    noise(1..3)
    t = :erlang.start_timer(1, self(), :tick)
    IO.inspect(receive do: ({:timeout, ^t, m} -> m))
    t = :erlang.start_timer(60_000, self(), :tick)
    :erlang.cancel_timer(t, async: true)
    IO.inspect(receive do: ({:cancel_timer, ^t, left} -> left > 0))
    IO.inspect(length(drain()))
  end

  # The collector moves the messages, and other processes send more.
  defp collected do
    me = self()
    for p <- 1..4, do: spawn(fn -> for i <- 1..500, do: send(me, {:noise, {p, [i]}}) end)

    sums =
      for i <- 1..300 do
        ref = make_ref()
        spawn(fn -> send(me, {ref, Enum.to_list(1..rem(i, 30)//1)}) end)
        if rem(i, 3) == 0, do: receive(do: ({:noise, {1, _}} -> :ok))
        length(await(ref))
      end

    IO.inspect(Enum.sum(sums))
    left = for _ <- 1..1900, do: receive(do: ({:noise, {p, [i]}} -> {p, i}))
    IO.inspect({length(Enum.uniq(left)), drain()})
    IO.inspect(for p <- 1..4, l = for({^p, i} <- left, do: i), do: l == Enum.sort(l))
  end

  # Random sends and receives, compared with a list.
  defp model do
    :rand.seed(:exsss, {1, 2, 3})
    IO.inspect(Enum.uniq(for _ <- 1..200, do: run(60, [], [make_ref()])))
  end

  defp run(0, box, _), do: drain() == box

  defp run(n, box, refs) do
    ref = Enum.random(refs)

    case :rand.uniform(6) do
      1 ->
        run(n - 1, box, Enum.take([make_ref() | refs], 12))

      x when x in [2, 3] ->
        m = {Enum.random([ref, :noise]), n}
        send(self(), m)
        run(n - 1, box ++ [m], refs)

      4 ->
        {got, box} = take(box, &match?({:noise, _}, &1))
        ^got = receive(do: ({:noise, _} = m -> m), after: (0 -> nil))
        run(n - 1, box, refs)

      _ ->
        {got, box} = take(box, &match?({^ref, _}, &1))
        ^got = receive(do: ({^ref, _} = m -> m), after: (0 -> nil))
        run(n - 1, box, refs)
    end
  end

  defp take(box, f) do
    case Enum.find_index(box, f) do
      nil -> {nil, box}
      i -> List.pop_at(box, i)
    end
  end
end
