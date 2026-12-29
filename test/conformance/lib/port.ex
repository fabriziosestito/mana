defmodule Conf.Port do
  @moduledoc """
  System.cmd and System.shell with their options, and ports that run programs.
  """
  @sh ~c"/bin/sh"

  def go do
    cmd()
    output()
    ending()
    commands()
    signals()
    info()
    errors()
    owners()
    stream()
  end

  # Much more output than one port can have in the queue of the runtime.
  defp stream do
    opts = [:binary, :exit_status, args: ["-c", "head -c 20000000 /dev/zero"]]
    count = fn -> receive_all(Port.open({:spawn_executable, @sh}, opts), 0) end
    counts = Task.await_many(for(_ <- 1..4, do: Task.async(count)), :infinity)
    IO.puts("stream: #{inspect(counts)}")
  end

  defp receive_all(port, n) do
    receive do
      {^port, {:data, data}} -> receive_all(port, n + byte_size(data))
      {^port, {:exit_status, 0}} -> n
    end
  end

  defp try_it(name, f) do
    result =
      try do
        inspect(f.(), limit: 60)
      rescue
        e in ArgumentError -> inspect(e.__struct__)
        e -> inspect(e)
      catch
        kind, reason -> inspect({kind, reason})
      end

    IO.puts("#{name}: #{result}")
  end

  defp cmd do
    try_it("cmd", fn -> System.cmd("echo", ["hi", "a b", "é"]) end)
    try_it("status", fn -> System.cmd("sh", ["-c", "echo out; exit 3"]) end)
    try_it("cd", fn -> System.cmd("pwd", [], cd: "/") end)
    try_it("env", fn -> env() end)
    script = "echo out; echo err >&2"
    try_it("stderr", fn -> System.cmd("sh", ["-c", script], stderr_to_stdout: true) end)
    try_it("into", fn -> System.cmd("printf", ["a\\nb\\nccc"], into: [], lines: 2) end)
    try_it("lines", fn -> System.cmd("printf", ["a\\n\\nb\\n"], into: [], lines: 1024) end)
    try_it("arg0", fn -> System.cmd("/bin/sh", ["-c", "echo $0"], arg0: "zero") end)
    try_it("parallelism", fn -> System.cmd("true", [], parallelism: true) end)
    try_it("missing", fn -> System.cmd("no-such-program", []) end)
    try_it("bad option", fn -> System.cmd("true", [], foo: 1) end)
    try_it("bad cd", fn -> System.cmd("pwd", [], cd: "/no/such") end)
    try_it("shell", fn -> System.shell("echo a; echo b 1>&2 | cat; exit 2") end)
    try_it("os cmd", fn -> {:os.cmd(~c"echo hi; echo err >&2"), :os.cmd(~c"exit 3")} end)
    {big, 0} = System.cmd("sh", ["-c", "yes 0123456789 | head -c 3000000"])
    IO.inspect({byte_size(big), binary_part(big, 2_999_989, 11)})
    tasks = for i <- 1..20, do: Task.async(fn -> System.cmd("echo", ["#{i}"]) end)
    IO.inspect(Task.await_many(tasks) |> Enum.map(&elem(&1, 0)) |> Enum.join())
  end

  defp env do
    System.put_env("CONF_PORT_A", "1")
    System.put_env("CONF_PORT_B", "2")
    env = [{"CONF_PORT_A", nil}, {"CONF_PORT_C", "ü"}]
    script = "echo [$CONF_PORT_A] [$CONF_PORT_B] [$CONF_PORT_C]"
    System.cmd("sh", ["-c", script], env: env)
  end

  # The messages of the port. Neighbouring data is joined, because the chunks
  # vary.
  defp messages(port, wait \\ 300) do
    receive do
      {^port, {:data, data}} when is_binary(data) ->
        case messages(port, wait) do
          [{:data, more} | rest] when is_binary(more) -> [{:data, data <> more} | rest]
          rest -> [{:data, data} | rest]
        end

      {^port, message} -> [message | messages(port, wait)]
      {:EXIT, ^port, reason} -> [{:EXIT, reason} | messages(port, wait)]
      {:DOWN, _, :port, ^port, reason} -> [{:DOWN, reason} | messages(port, wait)]
    after
      wait -> []
    end
  end

  defp run(script, opts) do
    port = Port.open({:spawn_executable, @sh}, [{:args, ["-c", script]} | opts])
    {messages(port), Port.info(port) != nil}
  end

  defp output do
    try_it("binary", fn -> run("echo hi", [:binary]) end)
    try_it("list", fn -> run("echo hi", []) end)
    try_it("exit status", fn -> run("echo hi; exit 3", [:binary, :exit_status]) end)
    try_it("eof", fn -> run("echo hi", [:binary, :eof]) end)
    try_it("both", fn -> run("echo hi; exit 4", [:binary, :eof, :exit_status]) end)
    try_it("closed", fn -> run("exec >&-; sleep 0.1; exit 5", [:exit_status]) end)
    script = "printf 'ab\\n\\nabcdefghij\\nabcd\\nrest'"
    try_it("line", fn -> run(script, [:binary, :exit_status, line: 4]) end)
    try_it("line rest", fn -> run("printf rest", [:binary, line: 4]) end)
    try_it("line eof", fn -> run("printf rest", [:binary, :eof, :exit_status, line: 4]) end)
    try_it("in", fn -> run("echo x", [:binary, :in, :exit_status]) end)
    try_it("spawn", fn -> spawn_command("echo a 'b  c' $CONF_PORT_D") end)
    try_it("spawn missing", fn -> spawn_command("no-such-program a") |> List.last() end)
  end

  defp spawn_command(command) do
    env = [{~c"CONF_PORT_D", ~c"d"}]
    options = [:binary, :exit_status, :stderr_to_stdout, env: env]
    messages(Port.open({:spawn, command}, options))
  end

  defp ending do
    try_it("signal", fn -> run("kill -9 $$", [:exit_status]) end)
    try_it("large status", fn -> run("exit 300", [:exit_status]) end)
    script = "(sleep 0.1; echo late) & echo now; exit 7"
    try_it("background", fn -> run(script, [:binary, :exit_status]) end)
  end

  defp cat(opts \\ [:binary]), do: Port.open({:spawn_executable, ~c"/bin/cat"}, opts)

  defp answer(port) do
    receive do: ({^port, message} -> message)
  end

  defp commands do
    try_it("command", fn ->
      port = cat()
      sent = Port.command(port, ["ab", ?c])
      {sent, answer(port), Port.close(port), messages(port), Port.info(port)}
    end)

    try_it("send", fn ->
      port = cat()
      send(port, {self(), {:command, "abc"}})
      answer = answer(port)
      send(port, {self(), :close})
      {answer, messages(port), Port.info(port)}
    end)

    try_it("large command", fn ->
      port = cat()
      Port.command(port, String.duplicate("x", 1_000_000))
      size = receive_bytes(port, 1_000_000)
      Port.close(port)
      size
    end)

    # A close ends the input of the program.
    try_it("close ends", fn ->
      path = "/tmp/mana_conf_port_ended"
      File.rm(path)
      port = Port.open({:spawn_executable, @sh}, args: ["-c", "cat; echo end > #{path}"])
      Port.close(port)
      wait_for(path)
      {File.read(path), File.rm(path)}
    end)
  end

  defp receive_bytes(_, 0), do: 0

  defp receive_bytes(port, left) do
    {:data, data} = answer(port)
    receive_bytes(port, left - byte_size(data))
  end

  defp wait_for(path, tries \\ 200) do
    if tries > 0 and File.read(path) != {:ok, "end\n"} do
      Process.sleep(10)
      wait_for(path, tries - 1)
    end
  end

  defp signals do
    Process.flag(:trap_exit, true)
    try_it("exit normal", fn -> run("echo hi", [:binary, :exit_status]) end)

    try_it("cmd exit", fn ->
      {output, 0} = System.cmd("echo", ["x"])
      {output, receive do: ({:EXIT, port, reason} -> {is_port(port), reason})}
    end)

    try_it("exit", fn -> with_cat(&Process.exit(&1, :boom)) end)
    try_it("exit normal", fn -> with_cat(&Process.exit(&1, :normal)) end)
    try_it("bad signal", fn -> with_cat(&(send(&1, :hello) == :hello)) end)
    try_it("not the owner", fn -> with_cat(&(send(&1, {spawn(fn -> 0 end), :close}) != 0)) end)

    try_it("epipe", fn ->
      port = Port.open({:spawn_executable, @sh}, args: ["-c", "exec 0<&-; sleep 0.4"])
      Process.sleep(200)
      Port.command(port, "abc")
      messages(port)
    end)

    try_it("no input", fn ->
      port = Port.open({:spawn_executable, @sh}, [:in, args: ["-c", "sleep 0.1"]])
      Port.command(port, "abc")
      messages(port)
    end)

    try_it("unlink", fn -> with_cat(&{Process.unlink(&1), Port.close(&1)}) end)

    try_it("link", fn ->
      with_cat(&{Process.unlink(&1), Process.link(&1), Port.close(&1)})
    end)

    try_it("link closed", fn -> with_cat(&{Port.close(&1), Process.link(&1)}) end)
    Process.flag(:trap_exit, false)
    try_it("monitor", fn -> with_cat(&{is_reference(Port.monitor(&1)), Port.close(&1)}) end)
    try_it("monitor closed", fn -> with_cat(&{Port.close(&1), is_reference(Port.monitor(&1))}) end)

    try_it("demonitor", fn ->
      with_cat(&{Port.demonitor(Port.monitor(&1), [:flush]), Port.close(&1)})
    end)
  end

  defp with_cat(f) do
    port = cat()
    {f.(port), messages(port, 100)}
  end

  defp info do
    try_it("info", fn ->
      port = cat()
      info = Port.info(port)
      Port.command(port, "abc")
      answer(port)
      me = self()

      {Keyword.keys(info), info[:name], info[:links] == [me], info[:connected] == me,
       info[:input], is_integer(info[:os_pid]), is_integer(info[:id]), Port.info(port, :input),
       Port.info(port, :output), Port.info(port, :registered_name), port in Port.list(),
       is_port(port), is_pid(port), Port.close(port), port in Port.list()}
    end)
  end

  defp errors do
    for option <- [
          :nope,
          {:nope, 1},
          {:line, 0},
          {:env, [:x]},
          {:env, [{"A", "b"}]},
          {:args, [1]},
          {:parallelism, 3},
          {:packet, 3},
          :hide,
          :stream
        ] do
      try_it("option #{inspect(option)}", fn -> is_port(cat([option])) end)
    end

    try_it("no list", fn -> cat(:x) end)
    try_it("name", fn -> Port.open(:foo, []) end)
    try_it("args", fn -> Port.open({:spawn, "cat"}, args: ["a"]) end)
    try_it("missing", fn -> Port.open({:spawn_executable, "/no/such"}, []) end)
    try_it("not executable", fn -> Port.open({:spawn_executable, "/etc/hosts"}, []) end)
    port = cat()
    Port.close(port)
    try_it("close closed", fn -> Port.close(port) end)
    try_it("command closed", fn -> Port.command(port, "x") end)
    try_it("connect closed", fn -> Port.connect(port, self()) end)
    try_it("info closed", fn -> {Port.info(port), Port.info(port, :name)} end)
    try_it("send closed", fn -> send(port, :x) end)
    try_it("exit closed", fn -> {Process.exit(port, :x), Process.unlink(port)} end)
    try_it("not a port", fn -> Port.command(1, "x") end)
    try_it("bad item", fn -> :erlang.port_info(cat(), :foo) end)
    try_it("bad monitor", fn -> :erlang.monitor(:port, self()) end)
  end

  defp owners do
    me = self()
    {_, ref} = spawn_monitor(fn -> send(me, {:port, cat()}) end)
    port = receive do: ({:port, port} -> port)
    receive do: ({:DOWN, ^ref, _, _, reason} -> IO.inspect(reason))
    IO.inspect(Port.info(port))

    port = cat()

    other =
      spawn(fn ->
        send(me, {:other, answer(port)})
        receive do: (:stop -> :ok)
      end)

    IO.inspect(Port.connect(port, other))
    Port.command(port, "z")
    IO.inspect(receive do: ({:other, message} -> message))
    IO.inspect(Port.info(port)[:connected] == other)
    send(other, :stop)

    # The end of a port with another reason kills a linked process.
    {_, ref} = spawn_monitor(fn -> Process.exit(cat(), :boom) && Process.sleep(5000) end)
    receive do: ({:DOWN, ^ref, _, _, reason} -> IO.inspect(reason))
  end
end
