defmodule Conf.SocketClose do
  @moduledoc """
  What a timeout of a send leaves on the wire, and what a close leaves in the
  mailbox.
  """

  @frame 65_536

  def go do
    timed_out_send()
    dead_sender()
    closed_messages()
  end

  # The peer gets the frame of the send that timed out before the next frame.
  defp timed_out_send do
    {client, server} = pair(send_timeout: 200, sndbuf: 4096)
    sent = send_until_timeout(client, 0)
    reader = Task.async(fn -> read_all(server, []) end)
    :gen_tcp.controlling_process(server, reader.pid)
    IO.inspect(send_when_ready(client, frame(sent + 1)))
    :gen_tcp.shutdown(client, :write)
    data = Task.await(reader, 60_000)
    IO.inspect({byte_size(data) - (sent + 2) * @frame, whole?(data, 0)})
    :gen_tcp.close(client)
  end

  # The reader never blocks for long, so the send ends before its timeout.
  defp send_when_ready(client, data) do
    Process.sleep(500)
    :gen_tcp.send(client, data)
  end

  defp send_until_timeout(client, n) do
    case :gen_tcp.send(client, frame(n)) do
      :ok -> send_until_timeout(client, n + 1)
      {:error, :timeout} -> n
    end
  end

  # The socket has another owner, so it survives a sender that dies.
  defp dead_sender do
    {client, server} = pair(sndbuf: 4096)
    data = :binary.copy("x", 4_000_000)
    {pid, ref} = spawn_monitor(fn -> :gen_tcp.send(client, data) end)
    Process.sleep(200)
    Process.exit(pid, :kill)
    receive do: ({:DOWN, ^ref, _, _, _} -> :ok)
    {:ok, got} = :gen_tcp.recv(server, byte_size(data), 30_000)
    IO.inspect(got == data)
    :gen_tcp.close(client)
    :gen_tcp.close(server)
  end

  defp closed_messages do
    left =
      for _ <- 1..200 do
        {client, server} = pair(active: true)
        :gen_tcp.close(server)
        if :rand.uniform(2) == 1, do: Process.sleep(1)
        :gen_tcp.close(client)
        receive do: ({:tcp_closed, ^client} -> 1), after: (0 -> 0)
      end

    IO.inspect(Enum.sum(left))
    Process.sleep(50)
    IO.inspect(Process.info(self(), :message_queue_len))
  end

  defp pair(opts) do
    {:ok, listener} = :gen_tcp.listen(0, [:binary, active: false, ip: {127, 0, 0, 1}])
    {:ok, port} = :inet.port(listener)
    {:ok, client} = :gen_tcp.connect({127, 0, 0, 1}, port, [:binary, active: false] ++ opts)
    {:ok, server} = :gen_tcp.accept(listener)
    :gen_tcp.close(listener)
    {client, server}
  end

  defp frame(n), do: <<n::32, :binary.copy(<<rem(n, 251)>>, @frame - 4)::binary>>

  defp whole?(<<data::binary-size(@frame), rest::binary>>, n),
    do: data == frame(n) and whole?(rest, n + 1)

  defp whole?(rest, _), do: rest == ""

  defp read_all(server, acc) do
    case :gen_tcp.recv(server, 0) do
      {:ok, data} -> read_all(server, [acc | data])
      {:error, :closed} -> IO.iodata_to_binary(acc)
    end
  end
end
