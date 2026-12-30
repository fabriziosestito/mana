defmodule Conf.LocalSocket do
  @moduledoc """
  `:gen_tcp` on a Unix domain socket.
  """

  def go do
    # Short, because the kernel limits the length of the path.
    dir = Path.join("/tmp", "mana-#{System.pid()}")
    File.mkdir!(dir)

    try do
      path = Path.join(dir, "a.sock")
      talk(dir, path)
      ends(path)
      bound(dir, path)
      many(Path.join(dir, "many.sock"))
      errors(dir)
      options(dir)
    after
      File.rm_rf!(dir)
    end
  end

  defp talk(dir, path) do
    {:ok, l} = :gen_tcp.listen(0, [:binary, active: false, ifaddr: {:local, path}])
    IO.inspect(File.exists?(path))
    IO.inspect(names(l, dir))
    {:ok, c} = :gen_tcp.connect({:local, path}, 0, [:binary, active: false])
    {:ok, s} = :gen_tcp.accept(l)
    IO.inspect(client: names(c, dir), accepted: names(s, dir))

    IO.inspect(:gen_tcp.send(c, "hello"))
    IO.inspect(:gen_tcp.recv(s, 0))
    IO.inspect(:gen_tcp.send(s, ["to", ?!]))
    IO.inspect(:gen_tcp.recv(c, 3))

    :ok = :inet.setopts(s, active: true, nodelay: true)
    :ok = :gen_tcp.send(c, "active")
    IO.inspect(receive do: ({:tcp, ^s, data} -> data))
    :ok = :gen_tcp.close(c)
    IO.inspect(receive do: ({:tcp_closed, ^s} -> :closed))
    :ok = :gen_tcp.close(l)
    IO.inspect({File.exists?(path), :gen_tcp.connect({:local, path}, 0, [])})
    File.rm!(path)
  end

  defp ends(path) do
    {:ok, l} = :gen_tcp.listen(0, [:local, :binary, active: false, ip: {:local, to_charlist(path)}])
    {:ok, c} = :gen_tcp.connect({:local, to_charlist(path)}, 0, [:local, :binary, active: false])
    {:ok, s} = :gen_tcp.accept(l, 1000)
    IO.inspect(:gen_tcp.accept(l, 10))
    :ok = :gen_tcp.send(s, "bye")
    :ok = :gen_tcp.shutdown(s, :write)
    IO.inspect(for _ <- 1..2, do: :gen_tcp.recv(c, 0))
    IO.inspect(:gen_tcp.send(c, "x"))
    Enum.each([c, s, l], &:gen_tcp.close/1)
    File.rm!(path)
  end

  # The client has a path too.
  defp bound(dir, path) do
    {:ok, l} = :gen_tcp.listen(0, [:binary, active: false, ifaddr: {:local, path}])
    own = {:local, Path.join(dir, "client é.sock")}
    {:ok, c} = :gen_tcp.connect({:local, path}, 0, [:binary, active: false, ifaddr: own])
    {:ok, s} = :gen_tcp.accept(l)
    IO.inspect(client: names(c, dir), accepted: names(s, dir))
    Enum.each([c, s, l], &:gen_tcp.close/1)
  end

  defp many(path) do
    {:ok, l} = :gen_tcp.listen(0, [:binary, active: false, backlog: 100, ifaddr: {:local, path}])
    size = 300_000

    server = fn ->
      for _ <- 1..20 do
        {:ok, s} = :gen_tcp.accept(l)
        {:ok, data} = :gen_tcp.recv(s, size)
        :ok = :gen_tcp.send(s, data)
        :ok = :gen_tcp.close(s)
      end
    end

    servers = for _ <- 1..2, do: Task.async(server)

    clients =
      for i <- 1..40 do
        Task.async(fn ->
          {:ok, c} = :gen_tcp.connect({:local, path}, 0, [:binary, active: false])
          data = String.duplicate(<<i>>, size)
          :ok = :gen_tcp.send(c, data)
          {:ok, back} = :gen_tcp.recv(c, size)
          :ok = :gen_tcp.close(c)
          back == data
        end)
      end

    IO.inspect(Enum.all?(Task.await_many(clients, 30_000)))
    Task.await_many(servers, 30_000)
    :ok = :gen_tcp.close(l)
  end

  defp errors(dir) do
    path = Path.join(dir, "b.sock")
    local = {:local, path}
    {:ok, l} = :gen_tcp.listen(0, ifaddr: local)
    IO.inspect(:gen_tcp.listen(0, ifaddr: local))
    :ok = :gen_tcp.close(l)
    File.rm!(path)
    IO.inspect(:gen_tcp.connect(local, 0, []))
    IO.inspect(:gen_tcp.listen(0, ifaddr: {:local, Path.join(dir, "none/c.sock")}))
    IO.inspect(:gen_tcp.listen(0, ifaddr: {:local, String.duplicate("x", 200)}))
    IO.inspect(:gen_tcp.listen(0, ifaddr: {:local, :name}))
    IO.inspect(:gen_tcp.listen(0, [:local]))

    ip = {127, 0, 0, 1}

    for {name, call} <- [
          listen_port: fn -> :gen_tcp.listen(1, ifaddr: local) end,
          listen_port_option: fn -> :gen_tcp.listen(0, port: 5, ifaddr: local) end,
          listen_inet: fn -> :gen_tcp.listen(0, [:inet, ifaddr: local]) end,
          listen_inet6: fn -> :gen_tcp.listen(0, [{:ifaddr, local}, :inet6]) end,
          listen_local_ip: fn -> :gen_tcp.listen(0, [:local, ip: ip]) end,
          connect_port: fn -> :gen_tcp.connect(local, 1, []) end,
          connect_inet: fn -> :gen_tcp.connect(local, 0, [:inet]) end,
          connect_from_ip: fn -> :gen_tcp.connect(local, 0, ip: ip) end,
          connect_ip: fn -> :gen_tcp.connect(ip, 9, [:local]) end,
          connect_ip_from_local: fn -> :gen_tcp.connect(ip, 9, ifaddr: local) end,
          connect_long: fn -> :gen_tcp.connect({:local, String.duplicate("x", 200)}, 0, []) end,
          connect_empty: fn -> :gen_tcp.connect({:local, ""}, 0, []) end,
          connect_atom: fn -> :gen_tcp.connect({:local, :name}, 0, []) end
        ] do
      IO.inspect({name, attempt(call)})
    end
  end

  defp options(dir) do
    path = Path.join(dir, "options.sock")
    list = [:binary, active: false, keepalive: true, linger: {true, 2}, ifaddr: {:local, path}]
    {:ok, l} = :gen_tcp.listen(0, list)
    {:ok, c} = :gen_tcp.connect({:local, path}, 0, active: false, mode: :list)
    {:ok, s} = :gen_tcp.accept(l)
    names = [:mode, :active, :keepalive, :linger]
    for socket <- [l, c, s], do: IO.inspect(:inet.getopts(socket, names))
    :ok = :gen_tcp.send(s, "list")
    IO.inspect(:gen_tcp.recv(c, 0))
  end

  defp attempt(call) do
    call.()
  rescue
    e -> e.__struct__
  catch
    :exit, {reason, stack} when is_list(stack) -> {:exit, reason}
    kind, reason -> {kind, reason}
  end

  defp names(socket, dir) do
    for name <- [&:inet.sockname/1, &:inet.peername/1, &:inet.port/1] do
      case name.(socket) do
        {:ok, {:local, path}} -> {:local, Path.relative_to(path, dir)}
        {:ok, path} -> Path.relative_to(path, dir)
        error -> error
      end
    end
  end
end
