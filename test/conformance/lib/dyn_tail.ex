defmodule Conf.DynTail do
  @moduledoc """
  Tail calls of a function known only at run time run in constant stack, yield,
  and raise the errors of any other call. A process that hibernates drops its
  stack.
  """

  @rounds 3_000_000

  def go do
    m = id(__MODULE__)
    show(m.count(m, @rounds, []))
    show(m.count_apply(m, :count_apply, @rounds, []))
    show(m.count_list([m, @rounds, []]))
    show(m.ping(m, id(Conf.DynTail.Other), @rounds))
    show(count_fun(&count_fun/2, @rounds))
    captured = {:captured, id(1)}
    show(count_closure(fn f, n -> closure_step(f, n, captured) end, @rounds))
    show(m.many(m, @rounds, 1, 2, 3, {4}, [5], "6"))
    show(apply(m, :many, id([m, @rounds, 1, 2, 3, {4}, [5], "6"])))
    server(m)
    hibernating()

    show(caught(fn -> m.nope(1) end))
    show(caught(fn -> m.count(1) end))
    show(caught(fn -> id(:no_module).nope(1, 2, 3, 4, 5, 6) end))
    show(caught(fn -> id(1).nope() end))
    show(caught(fn -> apply(m, id(:nope), id([1])) end))
    show(caught(fn -> apply(m, id("count"), id([1])) end))
    show(caught(fn -> apply(m, id(:count), id([1 | 2])) end))
    show(caught(fn -> apply(id(&count_fun/2), id([1 | 2])) end))
    show(caught(fn -> apply(id(&:lists.reverse/1), id([])) end))
    show(caught(fn -> apply(id(&:lists.reverse/1), id([1, 2, 3, 4, 5, 6, 7])) end))
    show(caught(fn -> apply(id(:not_a_fun), id([1])) end))
    show(caught(fn -> m.raise_later(m, 10) end))
    preempted(m)
  end

  def count(_, 0, acc), do: acc
  # The list keeps the collector busy.
  def count(m, n, acc), do: m.count(m, n - 1, [n | Enum.take(acc, 2)])

  def count_apply(_, _, 0, acc), do: acc
  def count_apply(m, f, n, acc), do: apply(m, f, [m, f, n - 1, [n | Enum.take(acc, 2)]])

  def count_list([_, 0, acc]), do: acc
  def count_list([m, n, acc]), do: apply(m, id_cheap(:count_list), [[m, n - 1, {n, elem_or_nil(acc)}]])

  def ping(_, _, 0), do: :ping_done
  def ping(me, other, n), do: other.pong(other, me, n - 1)

  def many(_, 0, a, b, c, d, e, f), do: {a, b, c, d, e, f}
  def many(m, n, a, b, c, {d}, [e], f), do: m.many(m, n - 1, b, c, a, {d + 1}, [e + 1], f)

  def raise_later(_, 0), do: :erlang.error({:later, id([1])})
  def raise_later(m, n), do: m.raise_later(m, n - 1)

  defp count_fun(_, 0), do: :fun_done
  defp count_fun(f, n), do: apply(f, args(f, n))

  defp count_closure(f, n), do: apply(f, args(f, n))
  defp closure_step(_, 0, captured), do: captured
  defp closure_step(f, n, _), do: apply(f, args(f, n))

  # The compiler does not see the length of the list.
  defp args(f, n), do: [f | tail(n - 1)]
  defp tail(n) when n >= 0, do: [n]
  defp tail(_), do: []

  defp elem_or_nil({n, _}), do: n
  defp elem_or_nil(_), do: nil

  defp id_cheap(x) when is_atom(x), do: x

  defp server(m) do
    me = self()
    pid = spawn_link(fn -> m.serve(m, me, 0) end)
    show(drive(pid, 500_000))
  end

  defp drive(pid, 0) do
    send(pid, :stop)
    receive(do: ({:served, n} -> n))
  end

  defp drive(pid, n) do
    send(pid, :tick)
    if rem(n - 1, 1000) == 0, do: receive(do: (:tock -> :ok))
    drive(pid, n - 1)
  end

  def serve(m, client, n) do
    receive do
      :tick ->
        if rem(n + 1, 1000) == 0, do: send(client, :tock)
        m.serve(m, client, n + 1)

      :stop ->
        send(client, {:served, n})
    end
  end

  # More endless loops than schedulers: this process runs only if they yield.
  defp preempted(m) do
    pids =
      for i <- 1..32 do
        if rem(i, 2) == 0,
          do: spawn(fn -> m.spin(m) end),
          else: spawn(fn -> apply(m, id(:spin_apply), id([m])) end)
      end

    show(receive(do: (:never -> :never), after: (20 -> :still_runs)))
    refs = for pid <- pids, do: Process.monitor(pid)
    for pid <- pids, do: Process.exit(pid, :kill)
    for ref <- refs, do: receive(do: ({:DOWN, ^ref, _, _, reason} -> reason))
    show(:all_killed)
  end

  def spin(m), do: m.spin(m)
  def spin_apply(m), do: apply(m, id_cheap(:spin_apply), [m])

  defp hibernating do
    me = self()

    for f <- [:sleeper, :lib_sleeper] do
      pid = spawn_link(__MODULE__, f, [me, 0, make_ref()])
      show({f, drive(pid, 300_000)})
    end

    {:ok, pid} = GenServer.start_link(Conf.DynTail.Sleeper, 0)

    for i <- 1..100_000 do
      GenServer.cast(pid, :tick)
      if rem(i, 100) == 0, do: GenServer.call(pid, :get)
    end

    show(GenServer.call(pid, :get))
    show(GenServer.stop(pid))

    # The process forgets its handlers and ends when the function returns.
    for {f, msg} <- [woken: :stop, woken: :raise, nope: :stop] do
      {pid, ref} = spawn_monitor(fn -> forgetful(me, f) end)
      send(pid, msg)
      show(receive(do: ({:DOWN, ^ref, _, _, reason} -> without_stack(reason))))
    end

    show(receive(do: (m -> m), after: (0 -> :no_message)))

    show(caught(fn -> :erlang.hibernate(id("m"), :f, []) end))
    show(caught(fn -> :erlang.hibernate(:m, id(1), []) end))
    show(caught(fn -> :erlang.hibernate(:m, :f, id([1 | 2])) end))
  end

  defp forgetful(client, f) do
    try do
      :erlang.hibernate(__MODULE__, id(f), [client])
    catch
      class, reason -> send(client, {:caught, class, reason})
    after
      send(client, :after)
    end

    send(client, :returned)
  end

  def woken(_) do
    receive do
      :stop -> :ignored
      :raise -> exit(:raised)
    end
  end

  defp without_stack({reason, stack}) when is_list(stack), do: reason
  defp without_stack(reason), do: reason

  def sleeper(client, n, ref) do
    case tick(client, n) do
      :stop -> send(client, {:served, n})
      :ok -> :erlang.hibernate(__MODULE__, :sleeper, [client, n + 1, ref])
    end
  end

  def lib_sleeper(client, n, ref) do
    case tick(client, n) do
      :stop -> send(client, {:served, n})
      :ok -> :proc_lib.hibernate(__MODULE__, :lib_sleeper, [client, n + 1, ref])
    end
  end

  defp tick(client, n) do
    receive do
      :tick ->
        if rem(n + 1, 1000) == 0, do: send(client, :tock)
        :ok

      :stop ->
        :stop
    end
  end

  defp show(x), do: :erlang.display(x)

  defp caught(f) do
    f.()
  catch
    class, reason -> {class, reason}
  end

  # Keeps the value unknown to the compiler.
  defp id(x) do
    Process.put(:id, x)
    Process.get(:id)
  end
end

defmodule Conf.DynTail.Other do
  def pong(_, _, 0), do: :pong_done
  def pong(me, other, n), do: other.ping(other, me, n - 1)
end

defmodule Conf.DynTail.Sleeper do
  use GenServer

  def init(n), do: {:ok, n, :hibernate}
  def handle_cast(:tick, n), do: {:noreply, n + 1, :hibernate}
  def handle_call(:get, _, n), do: {:reply, n, n, :hibernate}
end
