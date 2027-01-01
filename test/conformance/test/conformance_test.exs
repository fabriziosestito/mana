# BEAM is the oracle. Every `Conf.*` module under lib/ with a `go/0` runs
# once on BEAM and once as a mana-compiled native binary. The BEAM run is a
# separate OS process, because `:erlang.display/1` bypasses the group
# leader and `capture_io` cannot see it. The two stdouts must match. There
# are no golden files.
programs = Conformance.programs()

if programs == [] do
  raise "no Conf.* programs with go/0 found — conformance suite is empty"
end

# ExUnit runs modules concurrently, not the tests of one module.
for {program, index} <- Enum.with_index(programs) do
  defmodule Module.concat(ConformanceTest, program) do
    use ExUnit.Case, async: true

    # The stdlib programs chase and compile about 200 beams on a cold cache.
    @moduletag timeout: 900_000
    @moduletag program: program
    @moduletag shard: Conformance.shard(index)

    test "native output matches BEAM", %{program: program} do
      app = Conformance.compile("#{program}.go/0", "mana_conf_#{program}")
      # stdout only. Both sides can emit crash reports on stderr.
      {native, status} = System.cmd(app, [])
      assert status == 0, "native #{program} crashed (exit #{status}):\n#{native}"
      {beam_out, 0} = Conformance.run_on_beam(program)

      {native, beam_out} = {normalize(native), normalize(beam_out)}

      assert native == beam_out,
             "output diverges from BEAM for #{program}:\n#{Conformance.diff(native, beam_out)}"
    end

    defp normalize(s) do
      s
      |> String.split("\n")
      |> Enum.map(&String.trim_trailing/1)
      |> Enum.join("\n")
      |> String.trim_trailing()
    end
  end
end

for {program, index} <- Enum.with_index(["Conf.Exit", "Conf.AppEnd", "Conf.LogEnd"]) do
  defmodule Module.concat([ConformanceTest, program, Ends]) do
    use ExUnit.Case, async: true

    @moduletag timeout: 900_000
    @moduletag program: program
    @moduletag shard: Conformance.shard(index)

    test "every end has the output and the exit status of BEAM", %{program: program} do
      app = Conformance.compile("#{program}.go/0", "mana_ends_#{program}")
      cases = Module.concat([program]).cases()

      compare = fn name ->
        opts = [env: [{"MANA_CONF_EXIT", name}]]
        {name, System.cmd(app, [], opts), Conformance.run_on_beam(program, opts)}
      end

      for {:ok, {name, native, beam}} <- Task.async_stream(cases, compare, timeout: :infinity) do
        assert {name, native} == {name, beam}
      end
    end
  end
end

# BEAM has no counterpart, so these tests state the expected output.
defmodule ConformanceTest.Native do
  use ExUnit.Case, async: true

  @moduletag timeout: 900_000
  @moduletag shard: Conformance.shard(3)

  test "a stack overflow ends the program with a message" do
    app = Conformance.compile("StackOverflow.main/0", "mana_stack_overflow")

    for pid <- 0..2, schedulers <- [1, 2] do
      env = [{"OVERFLOW_PID", "#{pid}"}, {"MANA_SCHEDULERS", "#{schedulers}"}]
      {output, status} = System.cmd(app, [], env: env, stderr_to_stdout: true)
      assert ["before #PID" <> id, message] = String.split(output, "\n", trim: true)
      assert message == "mana: stack overflow in process " <> id
      assert status == 70
    end
  end

  test "the reports of a program without the logger get lost" do
    app = Conformance.compile("SilentReports.main/0", "mana_silent_reports")
    counts = "%{active: 0, specs: 0, supervisors: 0, workers: 0}"

    for schedulers <- ["1", "8"], words <- [nil, "512"] do
      env = [{"MANA_SCHEDULERS", schedulers}, {"MANA_NURSERY_WORDS", words}]
      assert System.cmd(app, [], env: env) == {"true\n#{counts}\ntrue\n", 0}
    end
  end

  test "a segment that is not a whole number of bytes raises an error" do
    app = Conformance.compile("UnalignedSegment.main/0", "mana_unaligned_segment")

    for {mode, message} <- [
          {"match",
           "Elixir.UnalignedSegment: a binary segment that is not a whole number of bytes"},
          {"build", "a binary of 20 bits"}
        ] do
      env = [{"SEGMENT_MODE", mode}, {"SEGMENT_BITS", "10"}]
      {output, status} = System.cmd(app, [], env: env, stderr_to_stdout: true)
      assert output =~ "mana: reached an unsupported construct: #{message}\n"
      assert output =~ "{unsupported,<<\"#{message}\">>}"
      assert status == 1
    end
  end

  # BEAM stops its own applications first, so the output and the time differ.
  test "a signal ends a program that does not trap it" do
    app = Conformance.compile("SignalEnd.main/0", "mana_signal_end")

    for {name, output, status} <- [
          {"TERM", "before\n", 0},
          {"QUIT", "before\n", 0},
          {"USR1", "before\nReceived SIGUSR1\n", 1}
        ],
        busy <- [nil, "1"],
        schedulers <- ["1", "2"] do
      env = [{"SIGNAL_NAME", name}, {"SIGNAL_BUSY", busy}, {"MANA_SCHEDULERS", schedulers}]
      assert System.cmd(app, [], env: env, stderr_to_stdout: true) == {output, status}
    end
  end
end

defmodule ConformanceTest.BootApp do
  use ExUnit.Case, async: true

  @moduletag timeout: 900_000
  @moduletag shard: Conformance.shard(4)

  @boot_app Path.expand("../boot_app", __DIR__)

  test "boot_app starts, stops and fails as on BEAM" do
    out = compile_boot_app("boot", ["--app"])

    for mode <- ~w(stop stop_status stop_inside sigterm sigquit restart permanent_ends halt
                   error raises bad_return child_fails phase_fails) do
      env = [{"BOOT_MODE", mode}]
      native = System.cmd(Path.join(out, "app"), [], env: env)
      assert {mode, native} == {mode, boot_app_on_beam(out, "Mana.AppBoot.main()", env)}
    end

    for mode <- ~w(import config_raises) do
      env = [{"BOOT_MODE", mode}]
      assert {"", 1} = System.cmd(Path.join(out, "app"), [], env: env)
    end
  end

  test "the configuration is that of mix run" do
    out = compile_boot_app("settings", ["--entry", "BootApp.Settings.go/0"])
    env = [{"MIX_ENV", "mana"}, {"BOOT_MODE", "stop"}]
    args = ["run", "--no-compile", "--no-start", "-e", "BootApp.Settings.go()"]
    beam = System.cmd("mix", args, cd: @boot_app, env: env)
    assert System.cmd(Path.join(out, "app"), [], env: env) == beam
  end

  test "a program starts an application that only its .app file describes" do
    for {name, entry} <- [literal: "BootApp.Entry", dynamic: "BootApp.DynamicEntry"] do
      out = compile_boot_app("boot_#{name}", ["--entry", "#{entry}.go/0"])
      env = [{"BOOT_NAME", "boot_dep"}]
      {output, status} = System.cmd(Path.join(out, "app"), [], env: env)
      assert {output, status} == boot_app_on_beam(out, "#{entry}.go()", env)
      assert output =~ "terminate dep :shutdown"
      assert status == 3
    end
  end

  defp compile_boot_app(name, args) do
    out = Path.join(System.tmp_dir!(), "mana_#{name}")
    Conformance.mana_compile(["--out", out | args], cd: @boot_app, env: [{"MIX_ENV", "mana"}])
    out
  end

  defp boot_app_on_beam(out, expr, env) do
    ebins = Path.wildcard(Path.join(@boot_app, "_build/mana/lib/*/ebin"))
    paths = Enum.flat_map([out | ebins], &["-pa", &1])
    System.cmd("elixir", paths ++ ["-e", "Mana.Config.put(); " <> expr], env: env)
  end
end

# Release-style boot gate: `mix mana.compile --app` on the scaffolded
# Phoenix app. The SAME generated Mana.AppBoot module boots the app on
# both runtimes (the native binary and a plain `elixir -pa`, with no Mix
# on either side). The served landing page facts must agree.
defmodule ConformanceTest.PhxApp do
  use ExUnit.Case, async: true

  @moduletag timeout: 900_000
  @moduletag shard: Conformance.shard(5)

  test "phx_app --app serves the landing page identically on both runtimes" do
    phx_dir = Path.expand("../../../examples/phoenix/phx_app", __DIR__)
    Conformance.mana_compile(["--app"], cd: phx_dir, env: [{"MIX_ENV", "mana"}])

    native = with_server(:native, phx_dir, &request_facts/1)
    beam = with_server(:beam, phx_dir, &request_facts/1)
    assert native == beam

    assert %{root_status: "HTTP/1.1 200 OK", nope_status: "HTTP/1.1 404 Not Found"} =
             Map.take(native, [:root_status, :nope_status])
  end

  defp request_facts(port) do
    {status, headers, body} = http_get(port, "/")
    {status2, _h2, body2} = http_get(port, "/nope")

    %{
      root_status: status,
      content_type: Map.get(headers, "content-type"),
      framework: String.contains?(body, "Phoenix Framework"),
      csrf: String.contains?(body, "<meta name=\"csrf-token\""),
      cookie: Map.has_key?(headers, "set-cookie"),
      nope_status: status2,
      nope_marker: String.contains?(body2, "NoRouteError")
    }
  end

  defp with_server(kind, phx_dir, fun) do
    port = free_port()

    env = [
      {"PORT", Integer.to_string(port)},
      {"PHX_SERVER", "true"}
    ]

    spawn_args =
      case kind do
        :native ->
          {Path.join(phx_dir, "_mana/app"), []}

        :beam ->
          pa =
            [
              Path.join(phx_dir, "_mana")
              | Path.wildcard(Path.join(phx_dir, "_build/mana/lib/*/ebin"))
            ]
            |> Enum.flat_map(&["-pa", &1])

          {System.find_executable("elixir"),
           pa ++
             [
               "-e",
               ":logger.remove_handler(:default); Mana.Config.put(); Mana.AppBoot.start_all(); Process.sleep(:infinity)"
             ]}
      end

    {exe, args} = spawn_args

    os_pid =
      spawn_os(exe, args, env)

    try do
      wait_listening(port, 100)
      fun.(port)
    after
      System.cmd("kill", ["-9", Integer.to_string(os_pid)])
    end
  end

  defp spawn_os(exe, args, env) do
    port =
      Port.open({:spawn_executable, exe}, [
        :binary,
        args: args,
        env: Enum.map(env, fn {k, v} -> {String.to_charlist(k), String.to_charlist(v)} end)
      ])

    {:os_pid, os_pid} = Port.info(port, :os_pid)
    os_pid
  end

  defp free_port do
    {:ok, s} = :gen_tcp.listen(0, [])
    {:ok, port} = :inet.port(s)
    :gen_tcp.close(s)
    port
  end

  defp wait_listening(_port, 0), do: raise("server never started listening")

  defp wait_listening(port, tries) do
    case :gen_tcp.connect({127, 0, 0, 1}, port, [:binary, {:active, false}], 200) do
      {:ok, s} ->
        :gen_tcp.close(s)

      {:error, _} ->
        Process.sleep(100)
        wait_listening(port, tries - 1)
    end
  end

  defp http_get(port, path) do
    {:ok, c} = :gen_tcp.connect({127, 0, 0, 1}, port, [:binary, {:active, false}])
    :ok = :gen_tcp.send(c, "GET #{path} HTTP/1.1\r\nhost: t\r\n\r\n")
    {head, leftover} = read_head(c, "")
    [status | header_lines] = String.split(head, "\r\n", trim: true)

    headers =
      header_lines
      |> Enum.map(fn l ->
        [k, v] = String.split(l, ": ", parts: 2)
        {String.downcase(k), v}
      end)
      |> Map.new()

    len = String.to_integer(Map.get(headers, "content-length", "0"))
    body = read_body(c, leftover, len)
    :ok = :gen_tcp.close(c)
    {status, headers, body}
  end

  defp read_head(c, acc) do
    case :binary.split(acc, "\r\n\r\n") do
      [head, rest] ->
        {head, rest}

      _ ->
        {:ok, chunk} = :gen_tcp.recv(c, 0, 10_000)
        read_head(c, acc <> chunk)
    end
  end

  defp read_body(_c, buf, len) when byte_size(buf) >= len, do: binary_part(buf, 0, len)

  defp read_body(c, buf, len) do
    {:ok, more} = :gen_tcp.recv(c, len - byte_size(buf), 10_000)
    read_body(c, buf <> more, len)
  end
end

# Conf.MapCollide only tests colliding keys while these hashes are equal.
defmodule ConformanceTest.CollidingKeys do
  use ExUnit.Case, async: true

  @moduletag shard: Conformance.shard(0)

  test "the colliding keys have one hash on BEAM" do
    :erts_debug.set_internal_state(:available_internal_state, true)
    hash = &:erts_debug.get_internal_state({:internal_hash, &1})
    keys = CollidingKeys.keys(40)
    assert length(Enum.uniq(keys)) == 40
    assert [_] = keys |> Enum.map(hash) |> Enum.uniq()
  end
end
