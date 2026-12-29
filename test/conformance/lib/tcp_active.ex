defmodule Conf.TcpActive do
  @moduledoc """
  Active sockets deliver in order, several processes accept on one listener,
  and a socket belongs to its owner.
  """

  @opts [:binary, {:active, false}]
  @chunks 4000

  def go do
    {:ok, l} = :gen_tcp.listen(0, @opts)
    {:ok, port} = :inet.port(l)
    for mode <- [true, :once], do: ordered(l, port, mode)
    acceptors(l, port)
    owner(l, port)
    stale(port)
    :ok = :gen_tcp.close(l)
    :ok
  end

  defp connect(port, opts \\ @opts), do: :gen_tcp.connect({127, 0, 0, 1}, port, opts)

  defp ordered(l, port, mode) do
    spawn(fn ->
      {:ok, s} = connect(port)
      for i <- 1..@chunks, do: :ok = :gen_tcp.send(s, <<i::32, 0::unit(8)-size(60)>>)
      :ok = :gen_tcp.close(s)
    end)

    {:ok, s} = :gen_tcp.accept(l)
    :ok = :inet.setopts(s, active: mode)
    all = collect(s, mode, [])
    IO.inspect({mode, all == for(i <- 1..@chunks, into: <<>>, do: <<i::32, 0::unit(8)-size(60)>>)})
  end

  defp collect(s, mode, acc) do
    receive do
      {:tcp, ^s, data} ->
        if mode == :once, do: :inet.setopts(s, active: :once)
        collect(s, mode, [acc, data])

      {:tcp_closed, ^s} ->
        IO.iodata_to_binary(acc)
    end
  end

  defp acceptors(l, port) do
    me = self()

    pids =
      for i <- 1..5 do
        spawn(fn ->
          {:ok, s} = :gen_tcp.accept(l)
          {:ok, "hi"} = :gen_tcp.recv(s, 2)
          send(me, {:accepted, i})
        end)
      end

    Process.sleep(20)

    socks =
      for _ <- pids do
        {:ok, s} = connect(port)
        :ok = :gen_tcp.send(s, "hi")
        s
      end

    IO.inspect(Enum.sort(for _ <- pids, do: receive(do: ({:accepted, i} -> i))))
    Enum.each(socks, &:gen_tcp.close/1)
  end

  defp owner(l, port) do
    me = self()
    {:ok, c} = connect(port)
    {:ok, s} = :gen_tcp.accept(l)
    dead = spawn(fn -> :ok end)
    ref = Process.monitor(dead)
    receive do: ({:DOWN, ^ref, _, _, _} -> :ok)
    IO.inspect(:gen_tcp.controlling_process(s, dead))
    spawn(fn -> send(me, {:other, :gen_tcp.controlling_process(s, self())}) end)
    IO.inspect(receive do: ({:other, r} -> r))

    # The death of the owner closes the socket.
    pid = spawn(fn -> receive do: (:stop -> :ok) end)
    :ok = :gen_tcp.controlling_process(s, pid)
    IO.inspect(:gen_tcp.recv(c, 0, 50))
    send(pid, :stop)
    IO.inspect(:gen_tcp.recv(c, 0, 5000))
    :ok = :gen_tcp.close(c)
  end

  # A closed socket does not reach a later one.
  defp stale(port) do
    {:ok, a} = connect(port)
    :ok = :gen_tcp.close(a)
    {:ok, b} = connect(port)
    IO.inspect(:gen_tcp.send(a, "x"))
    IO.inspect(:gen_tcp.send(b, "x"))
    :ok = :gen_tcp.close(b)
  end
end
