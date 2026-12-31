defmodule Conf.Tcp do
  @moduledoc """
  gen_tcp passive mode over loopback. The program listens on an ephemeral
  port that it never prints, runs an echo server process, and does
  exact-length recvs. TCP chunking is nondeterministic, but recv(S, N) is
  not. It also checks the timeout and closed paths.
  """

  def go do
    {:ok, l} = :gen_tcp.listen(0, [:binary, {:active, false}, {:reuseaddr, true}])
    {:ok, port} = :inet.port(l)
    IO.puts(inspect(port > 0 and port < 65536))

    parent = self()

    server =
      spawn(fn ->
        {:ok, s} = :gen_tcp.accept(l)
        # Echo a fixed script: 5 bytes, then 6 bytes, then a 4-byte quit.
        {:ok, d1} = :gen_tcp.recv(s, 5)
        :ok = :gen_tcp.send(s, d1)
        {:ok, d2} = :gen_tcp.recv(s, 6)
        :ok = :gen_tcp.send(s, [d2, "!"])
        {:ok, "quit"} = :gen_tcp.recv(s, 4)
        :ok = :gen_tcp.close(s)
        send(parent, {:server_done, byte_size(d1) + byte_size(d2)})
      end)

    {:ok, c} = :gen_tcp.connect({127, 0, 0, 1}, port, [:binary, {:active, false}])

    # peername and sockname agreement. The ports never print, only booleans.
    {:ok, {chost, cport}} = :inet.sockname(c)
    {:ok, {phost, pport}} = :inet.peername(c)
    IO.puts(inspect({chost, phost}))
    IO.puts(inspect(pport == port and cport != port))

    :ok = :gen_tcp.send(c, "hello")
    IO.puts(inspect(:gen_tcp.recv(c, 5)))

    :ok = :gen_tcp.send(c, "abcdef")
    IO.puts(inspect(:gen_tcp.recv(c, 3)))
    IO.puts(inspect(:gen_tcp.recv(c, 4)))

    # Nothing pending: recv with a timeout.
    IO.puts(inspect(:gen_tcp.recv(c, 1, 100)))

    :ok = :gen_tcp.send(c, "quit")

    receive do
      {:server_done, n} -> IO.puts(inspect({:server_done, n}))
    end

    # The server closed its end: reads drain to closed.
    IO.puts(inspect(:gen_tcp.recv(c, 1)))
    IO.puts(inspect(:gen_tcp.close(c)))

    # A connect to a dead port fails fast.
    {:ok, l2} = :gen_tcp.listen(0, [])
    {:ok, dead_port} = :inet.port(l2)
    :ok = :gen_tcp.close(l2)
    IO.puts(inspect(:gen_tcp.connect({127, 0, 0, 1}, dead_port, [], 1000)))

    # list mode
    {:ok, l3} = :gen_tcp.listen(0, [{:active, false}])
    {:ok, port3} = :inet.port(l3)

    spawn(fn ->
      {:ok, s} = :gen_tcp.accept(l3)
      :ok = :gen_tcp.send(s, "bytes")
      :ok = :gen_tcp.close(s)
    end)

    {:ok, c3} = :gen_tcp.connect(~c"localhost", port3, [{:active, false}])
    IO.puts(inspect(:gen_tcp.recv(c3, 5)))
    :ok = :gen_tcp.close(c3)
    :ok = :gen_tcp.close(l3)
    :ok = :gen_tcp.close(l)
    IO.puts(inspect(is_pid(server)))

    # Active mode: {tcp, S, Data} and {tcp_closed, S} arrive as real messages.
    {:ok, l4} = :gen_tcp.listen(0, [:binary, {:active, false}])
    {:ok, port4} = :inet.port(l4)

    spawn(fn ->
      {:ok, s} = :gen_tcp.accept(l4)
      :ok = :gen_tcp.send(s, "one")
      # Wait for the go-ahead so that the two messages cannot coalesce.
      {:ok, "go"} = :gen_tcp.recv(s, 2)
      :ok = :gen_tcp.send(s, "two")
      {:ok, "go"} = :gen_tcp.recv(s, 2)
      :ok = :gen_tcp.close(s)
    end)

    {:ok, c4} = :gen_tcp.connect({127, 0, 0, 1}, port4, [:binary, {:active, :once}])

    receive do
      {:tcp, ^c4, data} -> IO.puts(inspect({:active_once, data}))
    end

    # Active once is consumed: no further tcp messages arrive until re-armed.
    receive do
      {:tcp, ^c4, _} -> IO.puts("unexpected")
    after
      100 -> IO.puts(inspect(:quiet))
    end

    :ok = :gen_tcp.send(c4, "go")
    :ok = :inet.setopts(c4, [{:active, true}])

    receive do
      {:tcp, ^c4, data} -> IO.puts(inspect({:active_true, data}))
    end

    :ok = :gen_tcp.send(c4, "go")

    receive do
      {:tcp_closed, ^c4} -> IO.puts(inspect(:tcp_closed))
    end

    :ok = :gen_tcp.close(c4)
    :ok = :gen_tcp.close(l4)

    # controlling_process: messages follow the new owner.
    {:ok, l5} = :gen_tcp.listen(0, [:binary, {:active, false}])
    {:ok, port5} = :inet.port(l5)

    spawn(fn ->
      {:ok, s} = :gen_tcp.accept(l5)
      :ok = :gen_tcp.send(s, "for-child")
      :ok = :gen_tcp.close(s)
    end)

    {:ok, c5} = :gen_tcp.connect({127, 0, 0, 1}, port5, [:binary, {:active, false}])

    child =
      spawn(fn ->
        receive do
          {:tcp, s, data} ->
            send(parent, {:child_got, data})
            :gen_tcp.close(s)
        end
      end)

    :ok = :gen_tcp.controlling_process(c5, child)
    :ok = :inet.setopts(c5, [{:active, :once}])

    receive do
      {:child_got, data} -> IO.puts(inspect({:child_got, data}))
    end

    :ok = :gen_tcp.close(l5)

    # Many parked readers at once: each round trip parks both ends.
    {:ok, l6} = :gen_tcp.listen(0, [:binary, {:active, false}, {:backlog, 64}])
    {:ok, port6} = :inet.port(l6)

    for _ <- 1..8 do
      spawn(fn ->
        {:ok, s} = :gen_tcp.connect({127, 0, 0, 1}, port6, [:binary, {:active, false}])
        send(parent, {:pinged, ping(s, 200)})
        :ok = :gen_tcp.close(s)
      end)

      {:ok, s} = :gen_tcp.accept(l6)
      pid = spawn(fn -> receive do: (:start -> echo(s)) end)
      :ok = :gen_tcp.controlling_process(s, pid)
      send(pid, :start)
    end

    rounds =
      for _ <- 1..8 do
        receive do
          {:pinged, n} -> n
        end
      end

    IO.puts(inspect({:rounds, Enum.sum(rounds)}))

    # An exact recv that is larger than one read of the socket.
    spawn(fn ->
      {:ok, s} = :gen_tcp.accept(l6)
      :ok = :gen_tcp.send(s, :binary.copy("x", 300_000))
      {:ok, "ok"} = :gen_tcp.recv(s, 2)
      :ok = :gen_tcp.close(s)
    end)

    {:ok, c6} = :gen_tcp.connect({127, 0, 0, 1}, port6, [:binary, {:active, false}])
    {:ok, big} = :gen_tcp.recv(c6, 300_000)
    IO.puts(inspect(big == :binary.copy("x", 300_000)))
    :ok = :gen_tcp.send(c6, "ok")
    IO.puts(inspect(:gen_tcp.recv(c6, 0)))
    :ok = :gen_tcp.close(c6)
    :ok = :gen_tcp.close(l6)

    :ok
  end

  defp ping(_s, 0), do: 0

  defp ping(s, n) do
    :ok = :gen_tcp.send(s, "ping")
    {:ok, "ping"} = :gen_tcp.recv(s, 4)
    1 + ping(s, n - 1)
  end

  defp echo(s) do
    case :gen_tcp.recv(s, 4) do
      {:ok, d} ->
        :ok = :gen_tcp.send(s, d)
        echo(s)

      {:error, :closed} ->
        :gen_tcp.close(s)
    end
  end
end
