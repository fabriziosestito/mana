defmodule Conf.TcpErrors do
  @moduledoc """
  What the functions of `:gen_tcp` and `:inet` return for a socket whose
  connection has ended, a closed socket, a listening socket, and an active one.
  """

  @loopback {127, 0, 0, 1}

  def go do
    # BEAM logs the data that a port rejects.
    :logger.set_primary_config(:level, :none)

    for exit_on_close <- [true, false] do
      IO.puts("exit_on_close: #{exit_on_close}")
      sequences(exit_on_close)
      after_the_end(exit_on_close)
      active_end(exit_on_close)
      resets(exit_on_close)
    end

    closed()
    listener()
    bad_arguments()
    active()
    second_recv()
    accepted_linger()
    timed_out_close()
    stats()
  end

  # The peer has closed the connection, and each letter is a call.
  defp sequences(exit_on_close) do
    for calls <- [~w(r r r s s), ~w(s s s r r s), ~w(w w r r w s s), ~w(r s s r s s r)] do
      {c, s} = pair(exit_on_close: exit_on_close)
      :ok = :gen_tcp.send(s, "abc")
      {:ok, "abc"} = :gen_tcp.recv(c, 0)
      :ok = :gen_tcp.close(s)
      Process.sleep(30)

      results =
        for call <- calls do
          Process.sleep(20)
          {call, call(call, c)}
        end

      IO.inspect(results)
      :gen_tcp.close(c)
    end
  end

  defp call("r", c), do: :gen_tcp.recv(c, 0, 1000)
  defp call("s", c), do: :gen_tcp.send(c, "x")
  defp call("w", c), do: :gen_tcp.shutdown(c, :write)

  defp after_the_end(exit_on_close) do
    {c, s} = pair(exit_on_close: exit_on_close)
    :ok = :gen_tcp.close(s)
    Process.sleep(30)
    IO.inspect(:gen_tcp.recv(c, 0))
    # The second send finds the reset of the peer.
    for _ <- 1..3, do: {:gen_tcp.send(c, "x"), Process.sleep(20)}
    IO.inspect(:inet.peername(c))
    IO.inspect(:inet.sockname(c))
    IO.inspect(:inet.port(c))
    IO.inspect(:gen_tcp.accept(c))
    IO.inspect(:gen_tcp.shutdown(c, :read_write))
    IO.inspect(:gen_tcp.controlling_process(c, self()))
    IO.inspect(:inet.getopts(c, [:active, :mode]))
    IO.inspect(:inet.setopts(c, active: true))
    IO.inspect(tags(c))
    IO.inspect(:inet.getopts(c, [:active]))
    IO.inspect(:gen_tcp.close(c))
  end

  defp active_end(exit_on_close) do
    for mode <- [true, :once, 5] do
      {c, s} = pair(exit_on_close: exit_on_close, active: mode)
      :ok = :gen_tcp.close(s)
      IO.inspect({mode, tags(c)})
      IO.inspect(:inet.getopts(c, [:active]))
      IO.inspect(:gen_tcp.recv(c, 0))
      IO.inspect(:inet.setopts(c, active: :once))
      IO.inspect(tags(c))
      IO.inspect(:inet.setopts(c, active: false))
      IO.inspect(:gen_tcp.recv(c, 0))
      :gen_tcp.close(c)
    end
  end

  defp resets(exit_on_close) do
    for show <- [false, true], calls <- [~w(s s r r s), ~w(r r s s)] do
      # BEAM sends the reason again to a socket that stays open.
      if exit_on_close or hd(calls) == "s" do
        {c, s} = pair(exit_on_close: exit_on_close, show_econnreset: show)
        :ok = :inet.setopts(s, linger: {true, 0})
        :ok = :gen_tcp.close(s)
        Process.sleep(30)
        IO.inspect({show, for(call <- calls, do: {call, call(call, c)})})
        IO.inspect({:inet.setopts(c, active: true), tags(c)})
        :gen_tcp.close(c)
      end
    end
  end

  defp closed do
    IO.puts("closed")
    {c, _s} = pair([])
    {:ok, l} = :gen_tcp.listen(0, [])

    for socket <- [c, l] do
      :ok = :gen_tcp.close(socket)
      IO.inspect(:inet.peername(socket))
      IO.inspect(:inet.sockname(socket))
      IO.inspect(:inet.port(socket))
      IO.inspect(:inet.getstat(socket))
      IO.inspect(:inet.getstat(socket, [:recv_cnt]))
      IO.inspect(:gen_tcp.recv(socket, 0))
      IO.inspect(attempt(fn -> :gen_tcp.recv(socket, -1) end))
      IO.inspect(:gen_tcp.send(socket, "a"))
      IO.inspect(:gen_tcp.send(socket, :a))
      IO.inspect(:gen_tcp.shutdown(socket, :write))
      IO.inspect(:gen_tcp.accept(socket))
      IO.inspect(:gen_tcp.controlling_process(socket, self()))
      IO.inspect(:gen_tcp.close(socket))
    end
  end

  defp listener do
    IO.puts("listener")
    {:ok, l} = :gen_tcp.listen(0, active: false)
    IO.inspect(:inet.peername(l))
    IO.inspect(:gen_tcp.recv(l, 0))
    IO.inspect(:gen_tcp.send(l, "x"))
    IO.inspect(:gen_tcp.shutdown(l, :write))
    IO.inspect(:gen_tcp.accept(l, 0))
    IO.inspect(:inet.getstat(l))
    :ok = :gen_tcp.close(l)
  end

  defp bad_arguments do
    IO.puts("arguments")
    {c, s} = pair([])
    IO.inspect(:gen_tcp.accept(s))
    IO.inspect(:gen_tcp.accept(s, 0))
    IO.inspect(:gen_tcp.send(c, 12))
    IO.inspect(:gen_tcp.send(c, [0, [1 | <<2>>], [[]]]))
    IO.inspect(:gen_tcp.recv(s, 4))
    IO.inspect(:gen_tcp.send(c, ""))
    IO.inspect(:gen_tcp.recv(s, 0, 20))

    for data <- [300, -1, :a, 1.5, {}, [300], ["ab" | 3], ["ab", :c], %{}] do
      IO.inspect({data, :gen_tcp.send(c, data)})
    end

    for size <- [-1, :a, 0x4000001] do
      IO.inspect({size, attempt(fn -> :gen_tcp.recv(s, size, 20) end)})
    end

    IO.inspect(attempt(fn -> :gen_tcp.recv(s, 0, :a) end))
    IO.inspect(attempt(fn -> :gen_tcp.shutdown(s, :foo) end))
    IO.inspect(attempt(fn -> :gen_tcp.controlling_process(s, :a) end))
    Enum.each([c, s], &:gen_tcp.close/1)
  end

  defp active do
    IO.puts("active")
    {c, s} = pair([])

    for mode <- [true, :once, 3] do
      :ok = :inet.setopts(c, active: mode)
      IO.inspect(:gen_tcp.recv(c, 0, 20))
    end

    Enum.each([c, s], &:gen_tcp.close/1)
  end

  defp second_recv do
    IO.puts("second recv")
    me = self()
    {c, s} = pair([])
    spawn(fn -> send(me, {:first, :gen_tcp.recv(c, 3)}) end)
    Process.sleep(50)
    IO.inspect(:gen_tcp.recv(c, 0, 20))
    IO.inspect(:gen_tcp.recv(c, 0))
    :ok = :gen_tcp.send(s, "one")
    IO.inspect(receive do: ({:first, result} -> result))
    :ok = :gen_tcp.send(s, "two")
    IO.inspect(:gen_tcp.recv(c, 0))
    IO.inspect(:gen_tcp.recv(c, 0, 20))
    IO.inspect(:gen_tcp.recv(c, 0, 20))
    Enum.each([c, s], &:gen_tcp.close/1)
  end

  defp accepted_linger do
    for linger <- [{true, 3}, {false, 0}, {true, 0}] do
      {:ok, l} = :gen_tcp.listen(0, active: false, ip: @loopback, linger: linger)
      {:ok, port} = :inet.port(l)
      {:ok, c} = :gen_tcp.connect(@loopback, port, active: false)
      {:ok, s} = :gen_tcp.accept(l)
      IO.inspect({:inet.getopts(l, [:linger]), :inet.getopts(s, [:linger])})
      Enum.each([c, s, l], &:gen_tcp.close/1)
    end
  end

  defp timed_out_close do
    {c, s} = pair(send_timeout: 50, send_timeout_close: true)
    IO.inspect(send_until_error(c, String.duplicate("x", 100_000)))
    IO.inspect(:gen_tcp.send(c, "x"))
    IO.inspect(:inet.getopts(c, [:active]))
    Enum.each([c, s], &:gen_tcp.close/1)
  end

  defp send_until_error(socket, data) do
    case :gen_tcp.send(socket, data) do
      :ok -> send_until_error(socket, data)
      error -> error
    end
  end

  defp stats do
    IO.puts("stats")
    {c, s} = pair([])
    IO.inspect(:inet.getstat(c))

    for data <- ["abcde", "a", "", String.duplicate("z", 100)] do
      :ok = :gen_tcp.send(c, data)
    end

    IO.inspect(:inet.getstat(c))

    for size <- [3, 1, 60, 42] do
      {:ok, data} = :gen_tcp.recv(s, size)
      IO.inspect({byte_size(data), :inet.getstat(s)})
    end

    :ok = :inet.setopts(s, active: true)

    for size <- [3, 50, 7] do
      :ok = :gen_tcp.send(c, String.duplicate("w", size))
      receive do: ({:tcp, ^s, _} -> :ok)
    end

    IO.inspect(:inet.getstat(s))
    IO.inspect(:inet.getstat(s, [:recv_cnt, :send_oct, :recv_cnt, :send_pend]))
    IO.inspect(:inet.getstat(s, []))
    IO.inspect(:inet.getstat(s, [:foo]))
    IO.inspect(attempt(fn -> :inet.getstat(s, :foo) end))
    Enum.each([c, s], &:gen_tcp.close/1)

    # The deviation is negative.
    {c, s} = pair([])
    :ok = :gen_tcp.send(c, String.duplicate("z", 100))
    for size <- [90, 1], do: {:ok, _} = :gen_tcp.recv(s, size)
    IO.inspect(:inet.getstat(s))
  end

  defp attempt(fun) do
    fun.()
  rescue
    e -> e.__struct__
  end

  # The kinds of the messages of the socket.
  defp tags(socket) do
    receive do
      message when elem(message, 1) == socket -> [Tuple.delete_at(message, 1) | tags(socket)]
    after
      50 -> []
    end
  end

  defp pair(opts) do
    {:ok, l} = :gen_tcp.listen(0, [:binary, active: false, ip: @loopback])
    {:ok, port} = :inet.port(l)
    {:ok, c} = :gen_tcp.connect(@loopback, port, [:binary, active: false] ++ opts)
    {:ok, s} = :gen_tcp.accept(l)
    :ok = :gen_tcp.close(l)
    {c, s}
  end
end
