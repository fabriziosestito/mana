defmodule Conf.TcpMany do
  @moduledoc """
  Conformance program for many processes that wait on sockets at the same time:
  every client gets the messages of all the others.
  """

  @clients 50
  @messages 12

  def go do
    {:ok, listener} = :gen_tcp.listen(0, [:binary, active: false, packet: 0, backlog: 256])
    {:ok, port} = :inet.port(listener)
    room = spawn_link(fn -> room([]) end)
    spawn_link(fn -> accept(listener, room) end)
    main = self()
    tasks = for id <- 1..@clients, do: Task.async(fn -> client(port, id, main) end)
    for _ <- tasks, do: receive(do: (:joined -> :ok))
    Enum.each(tasks, &send(&1.pid, :start))
    IO.inspect(tasks |> Enum.map(&Task.await(&1, 60_000)) |> Enum.uniq())
  end

  defp accept(listener, room) do
    {:ok, socket} = :gen_tcp.accept(listener)

    pid =
      spawn(fn ->
        receive(do: (:go -> send(room, {:join, self()})))
        :ok = :gen_tcp.send(socket, "!")
        :inet.setopts(socket, active: :once)
        serve(socket, room)
      end)

    :ok = :gen_tcp.controlling_process(socket, pid)
    send(pid, :go)
    accept(listener, room)
  end

  defp serve(socket, room) do
    receive do
      {:tcp, ^socket, data} ->
        send(room, {:all, data})
        :inet.setopts(socket, active: :once)
        serve(socket, room)

      {:out, data} ->
        :gen_tcp.send(socket, data)
        serve(socket, room)

      {:tcp_closed, ^socket} ->
        :ok
    end
  end

  defp room(members) do
    receive do
      {:join, pid} ->
        room([pid | members])

      {:all, data} ->
        Enum.each(members, &send(&1, {:out, data}))
        room(members)
    end
  end

  defp client(port, id, main) do
    {:ok, socket} = :gen_tcp.connect(~c"localhost", port, [:binary, active: false])
    {:ok, "!"} = :gen_tcp.recv(socket, 1)
    send(main, :joined)
    receive(do: (:start -> :ok))
    # Another process sends while this one waits for data on the same socket.
    sender = Task.async(fn -> for _ <- 1..@messages, do: :gen_tcp.send(socket, <<id>>) end)
    {:ok, data} = :gen_tcp.recv(socket, @clients * @messages, 60_000)
    Task.await(sender)
    :gen_tcp.close(socket)
    data |> :binary.bin_to_list() |> Enum.frequencies() |> Enum.sort()
  end
end
