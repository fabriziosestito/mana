defmodule Conf.TcpOwner do
  @moduledoc """
  `:gen_tcp.controlling_process/2`: who can call it, and which messages of the
  socket go to the new owner.
  """

  @loopback {127, 0, 0, 1}
  @chunks 3000

  def go do
    callers()

    for mode <- [true, :once, 1, 2, 5, false], close <- [false, true], exit_on_close <- [true, false] do
      moved(mode, close, exit_on_close)
    end

    dead_owner()
    rest_goes_to_new_owner()
    for mode <- [true, :once, 7], do: relay(mode)
  end

  defp callers do
    {c, s} = pair([])
    me = self()
    other = idle()
    IO.inspect(:gen_tcp.controlling_process(c, me))
    IO.inspect(:gen_tcp.controlling_process(c, other))
    IO.inspect(:gen_tcp.controlling_process(c, other))
    IO.inspect(:gen_tcp.controlling_process(c, me))
    spawn(fn -> send(me, {:other, :gen_tcp.controlling_process(c, other)}) end)
    IO.inspect(receive do: ({:other, result} -> result))
    :gen_tcp.close(c)
    :gen_tcp.close(s)
  end

  # Both mailboxes after a move of three messages, some of them not read yet.
  defp moved(mode, close, exit_on_close) do
    {c, s} = pair(active: mode, exit_on_close: exit_on_close)
    send(self(), :before)

    for text <- ["one", "two", "three"] do
      :ok = :gen_tcp.send(s, text)
      Process.sleep(15)
    end

    send(self(), {:tcp, :other_socket, "x"})
    if close, do: :gen_tcp.close(s)
    Process.sleep(30)
    new = idle()
    result = :gen_tcp.controlling_process(c, new)
    Process.sleep(30)

    active =
      case :inet.getopts(c, [:active]) do
        {:ok, [active: active]} -> active
        error -> error
      end

    IO.inspect({mode, close, exit_on_close, result, active})
    IO.inspect(old: mailbox(self(), c), new: mailbox(new, c))
    flush()
    :gen_tcp.close(c)
    :gen_tcp.close(s)
    send(new, :stop)
  end

  # The messages are gone, and the socket is passive.
  defp dead_owner do
    {c, s} = pair(active: true)
    :ok = :gen_tcp.send(s, "lost")
    Process.sleep(30)
    dead = spawn(fn -> :ok end)
    ref = Process.monitor(dead)
    receive do: ({:DOWN, ^ref, _, _, _} -> :ok)
    IO.inspect(:gen_tcp.controlling_process(c, dead))
    IO.inspect({mailbox(self(), c), :inet.getopts(c, [:active])})
    :ok = :gen_tcp.send(s, "kept")
    IO.inspect(:gen_tcp.recv(c, 0))
    :gen_tcp.close(c)
    :gen_tcp.close(s)
  end

  defp rest_goes_to_new_owner do
    {c, s} = pair(active: 3)
    :ok = :gen_tcp.send(s, "one")
    Process.sleep(30)
    new = idle()
    IO.inspect(:gen_tcp.controlling_process(c, new))

    for text <- ["two", "three"] do
      :ok = :gen_tcp.send(s, text)
      Process.sleep(30)
    end

    IO.inspect({mailbox(self(), c), mailbox(new, c), :inet.getopts(c, [:active])})
    :ok = :gen_tcp.close(s)
    send(new, :stop)
  end

  # The socket goes from process to process while the data arrives. The collector
  # must get every byte in order.
  defp relay(mode) do
    {c, s} = pair(active: mode)
    collector = self()

    spawn(fn ->
      for i <- 1..@chunks, do: :ok = :gen_tcp.send(s, <<i::32>>)
      receive do: (:stop -> :gen_tcp.close(s))
    end)

    first = spawn(fn -> hop(c, mode, collector, 0) end)
    :ok = :gen_tcp.controlling_process(c, first)
    send(first, :yours)
    expected = for i <- 1..@chunks, into: <<>>, do: <<i::32>>
    data = collect([], 4 * @chunks)
    IO.inspect({mode, byte_size(data), data == expected})
    :gen_tcp.close(c)
  end

  defp hop(c, mode, collector, n) do
    receive do: (:yours -> :ok)
    take(c, mode, collector, rem(n, 4))
    next = spawn(fn -> hop(c, mode, collector, n + 1) end)

    case :gen_tcp.controlling_process(c, next) do
      :ok -> send(next, :yours)
      {:error, _} -> :done
    end
  end

  defp take(_, _, _, 0), do: :ok

  defp take(c, mode, collector, n) do
    receive do
      {:tcp, ^c, data} ->
        send(collector, {:data, data})
        if mode == :once, do: :inet.setopts(c, active: :once)
        take(c, mode, collector, n - 1)

      {:tcp_passive, ^c} ->
        :inet.setopts(c, active: mode)
        take(c, mode, collector, n)
    after
      20 ->
        # The count of an earlier owner can be used up.
        if is_integer(mode) and :inet.getopts(c, [:active]) == {:ok, [active: false]},
          do: :inet.setopts(c, active: mode)
    end
  end

  defp collect(acc, 0), do: acc |> Enum.reverse() |> IO.iodata_to_binary()

  defp collect(acc, left) do
    receive do
      {:data, data} -> collect([data | acc], left - byte_size(data))
    after
      10_000 -> collect(acc, 0)
    end
  end

  defp idle, do: spawn(fn -> receive do: (:stop -> :ok) end)

  defp mailbox(pid, socket) do
    {:messages, messages} = Process.info(pid, :messages)

    for message <- messages do
      if is_tuple(message) and elem(message, 1) == socket,
        do: Tuple.delete_at(message, 1),
        else: message
    end
  end

  defp flush do
    receive do
      _ -> flush()
    after
      0 -> :ok
    end
  end

  defp pair(opts) do
    {:ok, l} = :gen_tcp.listen(0, [:binary, active: false, ip: @loopback, nodelay: true])
    {:ok, port} = :inet.port(l)
    {:ok, c} = :gen_tcp.connect(@loopback, port, [:binary, active: false] ++ opts)
    {:ok, s} = :gen_tcp.accept(l)
    :ok = :gen_tcp.close(l)
    {c, s}
  end
end
