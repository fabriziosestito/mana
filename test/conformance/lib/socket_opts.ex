defmodule Conf.SocketOpts do
  @moduledoc """
  The options of a TCP socket: what `:inet.setopts/2`, connect, and listen
  accept, what `:inet.getopts/2` answers, and what the options do.
  """

  @loopback {127, 0, 0, 1}

  @names [
    :active,
    :mode,
    :packet,
    :packet_size,
    :header,
    :buffer,
    :sndbuf,
    :recbuf,
    :nodelay,
    :keepalive,
    :reuseaddr,
    :linger,
    :send_timeout,
    :send_timeout_close,
    :exit_on_close,
    :delay_send,
    :tos,
    :priority,
    :show_econnreset,
    :high_watermark,
    :low_watermark,
    :high_msgq_watermark,
    :low_msgq_watermark,
    :deliver,
    :reuseport,
    :dontroute,
    :ttl,
    :read_packets,
    :ipv6_v6only,
    :backlog,
    :binary,
    :ip,
    :port,
    :foo,
    {:raw, 6, 1, 4},
    {:raw, 6, 1, <<0, 0, 0, 0>>},
    {:raw, 6, 999, 4},
    {:raw, 6, 1},
    1
  ]

  @lists [
    [nodelay: true],
    [nodelay: false],
    [nodelay: :x],
    [keepalive: true],
    [keepalive: 1],
    [buffer: 5000],
    [buffer: 0],
    [buffer: -1],
    [buffer: :x],
    [sndbuf: 50000],
    [recbuf: 60000],
    [recbuf: -1],
    [linger: {true, 5}],
    [linger: {false, 0}],
    [linger: 5],
    [linger: {1, 1}],
    [send_timeout: 500],
    [send_timeout: :infinity],
    [send_timeout: -1],
    [send_timeout: 0],
    [send_timeout: 1.5],
    [send_timeout_close: true],
    [send_timeout_close: 1],
    [exit_on_close: false],
    [exit_on_close: 1],
    [delay_send: true],
    [delay_send: 1],
    [tos: 16],
    [tos: :a],
    [priority: 3],
    [priority: :a],
    [show_econnreset: true],
    [show_econnreset: 1],
    [high_watermark: 100],
    [low_watermark: 50],
    [low_watermark: :a],
    [packet: :raw],
    [packet: 0],
    [packet: 3],
    [packet: :foo],
    [packet_size: 100],
    [packet_size: -1],
    [header: 2],
    [header: 0],
    [header: -1],
    [mode: :list],
    [mode: :binary],
    [mode: :foo],
    [:list],
    [:binary],
    [active: 5],
    [active: -6],
    [active: 0],
    [active: 3],
    [active: 32767],
    [active: false],
    [active: -40000],
    [active: :foo],
    [reuseaddr: true],
    [backlog: 5],
    [foo: 1],
    [:foo],
    [ip: @loopback],
    [port: 1],
    [:inet],
    [{:raw, 6, 1, <<1::native-32>>}],
    [{:raw, 6, 1, 4}],
    [{:raw, 6, 9999, <<1::native-32>>}],
    [deliver: :term],
    [read_packets: 5],
    [ttl: 60],
    [ttl: 500],
    [nodelay: true, foo: 1],
    [active: false, mode: :binary, packet: :raw],
    [1],
    [{1, 2}]
  ]

  def go do
    {:ok, l} = :gen_tcp.listen(0, [:binary, active: false, reuseaddr: true, backlog: 10])
    {:ok, port} = :inet.port(l)
    {c, s} = pair(l, port, mode: :binary)

    for {label, socket} <- [listener: l, client: c, accepted: s], name <- @names do
      IO.inspect({label, name, :inet.getopts(socket, [name])})
    end

    IO.inspect(:inet.getopts(c, []))
    IO.inspect(:inet.getopts(c, [:nodelay, :active, :mode, :active]))
    IO.inspect(:inet.getopts(c, [:nodelay, :foo, :active]))

    for list <- @lists, do: set(c, list)
    :ok = :gen_tcp.close(c)
    IO.inspect({:inet.getopts(c, [:active]), :inet.setopts(c, active: true)})

    connects(l, port)
    listens()
    header(l, port)
    buffer(l, port)
    counted(l, port)
    reads_at_once(l, port)
    closed_first(l, port)
    passive_first(l, port)
    resets(l, port)
    send_timeouts(l, port)
    addresses()
  end

  defp pair(l, port, opts) do
    {:ok, c} = :gen_tcp.connect(@loopback, port, [active: false] ++ opts)
    {:ok, s} = :gen_tcp.accept(l)
    {c, s}
  end

  defp set(socket, list) do
    result = attempt(fn -> :inet.setopts(socket, list) end)

    names =
      case list do
        [{:raw, level, option, _}] -> [{:raw, level, option, 4}]
        [{name, _}] -> [name]
        [name] when is_atom(name) -> [:mode]
        _ -> [:nodelay, :mode, :active]
      end

    IO.inspect({list, result, :inet.getopts(socket, names), tags()})
  end

  defp attempt(f) do
    f.()
  rescue
    e -> e.__struct__
  catch
    kind, reason -> {kind, reason}
  end

  defp tags do
    receive do
      message -> [elem(message, 0) | tags()]
    after
      0 -> []
    end
  end

  # The messages without the socket.
  defp messages(count) do
    for _ <- List.duplicate(nil, count) do
      receive do
        message -> Tuple.delete_at(message, 1)
      after
        2000 -> :timeout
      end
    end
  end

  @shown [
    :nodelay,
    :active,
    :mode,
    :buffer,
    :recbuf,
    :linger,
    :send_timeout,
    :send_timeout_close,
    :reuseaddr,
    :keepalive,
    :packet
  ]

  defp connects(l, port) do
    for list <- [
          [nodelay: true, keepalive: true],
          [nodelay: :x],
          [foo: 1],
          [:foo],
          [active: :x],
          [ip: @loopback],
          [ifaddr: @loopback, port: 0],
          [send_timeout: 5000, send_timeout_close: true],
          [linger: {true, 3}],
          [backlog: 5],
          [buffer: 4000],
          [recbuf: 80000],
          [packet: 5],
          [{:raw, 6, 1, <<1::native-32>>}],
          [{:raw, {6, 1, <<1::native-32>>}}],
          [active: 5],
          [reuseaddr: false],
          [:inet],
          [:inet6],
          [mode: :foo],
          [show_econnreset: 1]
        ] do
      case attempt(fn -> :gen_tcp.connect(@loopback, port, list, 1000) end) do
        {:ok, socket} ->
          {:ok, accepted} = :gen_tcp.accept(l)
          IO.inspect({list, :inet.getopts(socket, @shown)})
          Enum.each([socket, accepted], &:gen_tcp.close/1)

        error ->
          IO.inspect({list, error})
      end
    end
  end

  defp listens do
    for list <- [
          [nodelay: true, keepalive: true],
          [nodelay: :x],
          [foo: 1],
          [active: :x],
          [ip: @loopback],
          [ip: :loopback],
          [ip: :any],
          [ip: {1, 2, 3}],
          [ip: {1, 2, 3, 4}],
          [backlog: 5],
          [send_timeout: 30000, send_timeout_close: true, reuseaddr: true, nodelay: true],
          [buffer: 4000],
          [reuseaddr: true, linger: {true, 30}],
          [mode: :foo],
          [active: :once],
          [active: 7],
          [:inet, :binary, {:tos, 16}]
        ] do
      case attempt(fn -> :gen_tcp.listen(0, list) end) do
        {:ok, l} ->
          {:ok, {ip, port}} = :inet.sockname(l)
          {:ok, c} = :gen_tcp.connect(@loopback, port, [])
          {:ok, s} = :gen_tcp.accept(l)
          IO.inspect({list, ip, :inet.getopts(l, @shown), :inet.getopts(s, @shown)})
          Enum.each([c, s, l], &:gen_tcp.close/1)

        error ->
          IO.inspect({list, error})
      end
    end
  end

  defp header(l, port) do
    {c, s} = pair(l, port, header: 2, mode: :list)

    for mode <- [:list, :binary], text <- ["hello", "ab", "h"] do
      :ok = :inet.setopts(c, mode: mode)
      :ok = :gen_tcp.send(s, text)
      IO.inspect({mode, :gen_tcp.recv(c, 0)})
      :ok = :gen_tcp.send(s, text)
      :ok = :inet.setopts(c, active: :once)
      IO.inspect({mode, messages(1)})
    end
  end

  defp buffer(l, port) do
    {c, s} = pair(l, port, buffer: 4, mode: :binary)
    :ok = :gen_tcp.send(s, "0123456789")
    {:ok, "0123456789"} = :gen_tcp.recv(c, 10)
    :ok = :gen_tcp.send(s, "0123456789")
    Process.sleep(100)
    IO.inspect(for _ <- 1..3, do: :gen_tcp.recv(c, 0))
    IO.inspect(:gen_tcp.recv(c, 0, 20))
    :ok = :gen_tcp.send(s, "0123456789")
    Process.sleep(100)
    :ok = :inet.setopts(c, active: true)
    IO.inspect(messages(3))
  end

  defp counted(l, port) do
    {c, s} = pair(l, port, mode: :binary)
    :ok = :inet.setopts(c, active: 2)

    for text <- ["one", "two"] do
      :ok = :gen_tcp.send(s, text)
      IO.inspect({messages(1), :inet.getopts(c, [:active])})
    end

    IO.inspect({messages(1), :inet.getopts(c, [:active])})
    :ok = :gen_tcp.send(s, "three")
    IO.inspect(:gen_tcp.recv(c, 0))
  end

  # The message is there when setopts returns.
  defp reads_at_once(l, port) do
    for mode <- [:once, 1, 5], take <- [4, 2] do
      {c, s} = pair(l, port, [])
      :ok = :gen_tcp.send(s, "resp")
      :ok = :gen_tcp.close(s)
      {:ok, _} = :gen_tcp.recv(c, take)
      Process.sleep(50)
      :ok = :inet.setopts(c, active: mode)

      receive do
        message when elem(message, 1) == c ->
          IO.inspect({mode, take, Tuple.delete_at(message, 1)})
      after
        0 -> IO.inspect({mode, take, :later})
      end

      :gen_tcp.close(c)
      flush(c)
    end
  end

  # If a call fails because the peer has closed the socket, the message is there.
  defp closed_first(l, port) do
    calls = [
      setopts: &:inet.setopts(&1, active: :once),
      getopts: &:inet.getopts(&1, [:active]),
      peername: &:inet.peername/1,
      controlling_process: &:gen_tcp.controlling_process(&1, self())
    ]

    for {name, call} <- calls do
      # Several clients at once, so that one scheduler reads the end of the stream of
      # a process that runs on another.
      me = self()

      clients =
        for _ <- 1..4 do
          spawn_link(fn -> send(me, {self(), Enum.count(1..75, fn _ -> late?(call, l, port) end)}) end)
        end

      IO.inspect({name, for(pid <- clients, do: receive(do: ({^pid, late} -> late)))})
    end
  end

  defp late?(call, l, port) do
    {:ok, c} = :gen_tcp.connect(@loopback, port, active: :once)
    {:ok, s} = :gen_tcp.accept(l)
    # It can be the connection of another client, which also closes.
    :ok = :gen_tcp.close(s)
    until_error(call, c)

    receive do
      {:tcp_closed, ^c} -> false
    after
      0 -> true
    end
  end

  # If a socket is passive, the last message is there.
  defp passive_first(l, port) do
    # A socket that the peer has closed is passive too.
    shown = fn c -> :inet.getopts(c, [:active]) in [{:ok, [active: false]}, {:error, :einval}] end

    calls = [
      once: {:once, shown},
      count: {1, shown},
      recv: {:once, fn c -> :gen_tcp.recv(c, 1, 0) in [{:error, :timeout}, {:error, :closed}] end},
      getstat: {true, fn c -> :inet.getstat(c, [:recv_cnt]) != {:ok, [recv_cnt: 0]} end},
      setopts: {true, fn c -> :inet.setopts(c, active: false) in [:ok, {:error, :einval}] end}
    ]

    me = self()

    for {name, {mode, passive?}} <- calls do
      clients =
        for _ <- 1..4 do
          spawn_link(fn ->
            send(me, {self(), Enum.count(1..75, fn _ -> stray?(l, port, mode, passive?) end)})
          end)
        end

      IO.inspect({name, for(pid <- clients, do: receive(do: ({^pid, late} -> late)))})
    end
  end

  defp stray?(l, port, mode, passive?) do
    {:ok, c} = :gen_tcp.connect(@loopback, port, active: mode)
    {:ok, s} = :gen_tcp.accept(l)
    :ok = :gen_tcp.send(s, "x")
    until_passive(c, passive?)
    data = fn time -> receive(do: ({:tcp, ^c, _} -> true), after: (time -> false)) end
    now = data.(0)
    stray = not now and data.(2)
    :gen_tcp.close(c)
    :gen_tcp.close(s)
    stray
  end

  defp until_passive(c, passive?), do: passive?.(c) || until_passive(c, passive?)

  defp until_error(call, socket) do
    case call.(socket) do
      {:error, _} -> :ok
      _ -> until_error(call, socket)
    end
  end

  defp flush(socket) do
    receive do
      message when elem(message, 1) == socket -> flush(socket)
    after
      0 -> :ok
    end
  end

  defp resets(l, port) do
    for show <- [false, true], active <- [false, true] do
      {c, s} = pair(l, port, show_econnreset: show)
      :ok = :inet.setopts(s, linger: {true, 0})
      if active, do: :ok = :inet.setopts(c, active: true)
      :ok = :gen_tcp.close(s)
      Process.sleep(50)

      if active do
        IO.inspect({show, messages(if(show, do: 2, else: 1))})
      else
        IO.inspect({show, :gen_tcp.recv(c, 0, 1000)})
      end
    end
  end

  defp send_timeouts(l, port) do
    for close <- [false, true] do
      {c, s} = pair(l, port, send_timeout: 100, send_timeout_close: close)
      IO.inspect({close, send_until_error(c, String.duplicate("x", 100_000))})
      :gen_tcp.close(s)
    end
  end

  defp send_until_error(socket, data) do
    case :gen_tcp.send(socket, data) do
      :ok -> send_until_error(socket, data)
      error -> error
    end
  end

  defp addresses do
    {:ok, l} = :gen_tcp.listen(0, ip: {0, 0, 0, 0, 0, 0, 0, 1})
    {:ok, {ip, port}} = :inet.sockname(l)
    IO.inspect(ip)

    for {host, list} <- [
          {{0, 0, 0, 0, 0, 0, 0, 1}, []},
          {{0, 0, 0, 0, 0, 0, 0, 1}, [:inet6]},
          {{0, 0, 0, 0, 0, 0, 0, 1}, [:inet]},
          {~c"localhost", [:inet6]},
          {@loopback, [:inet6]}
        ] do
      case :gen_tcp.connect(host, port, list, 2000) do
        {:ok, c} ->
          {:ok, {peer, ^port}} = :inet.peername(c)
          IO.inspect({host, list, peer})

        error ->
          IO.inspect({host, list, error})
      end
    end
  end
end
