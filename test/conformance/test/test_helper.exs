defmodule Conformance do
  @moduledoc """
  Builds the programs with mana and runs them on BEAM.

  Each build and each run is an OS process, so that the tests can be concurrent.
  Two tests must not share an output directory.
  """

  # Programs with `go/0`. lib/ compiles before the tests.
  def programs do
    for beam <- Path.wildcard(Path.join(Mix.Project.compile_path(), "Elixir.Conf.*.beam")),
        module = beam |> Path.basename(".beam") |> String.to_atom(),
        Code.ensure_loaded?(module) and function_exported?(module, :go, 0),
        do: inspect(module)
  end

  # `mix test --only shard:N` runs a part of the suite. MANA_SHARDS is the
  # number of parts.
  def shard(index) do
    rem(index, String.to_integer(System.get_env("MANA_SHARDS", "1"))) + 1
  end

  # The out dir survives across runs, because its manifest makes the next build
  # a single manac invocation. Only the binary must be fresh.
  def compile(entry, name) do
    out = Path.join(System.tmp_dir!(), name)
    mana_compile(["--no-compile", "--entry", entry, "--out", out], env: [{"MIX_ENV", "test"}])
    Path.join(out, "app")
  end

  # The builds of the tests are concurrent, so they do not compile the project.
  def compile_project do
    out = Path.join(System.tmp_dir!(), "mana_conf_project")
    mana_compile(["--entry", "Conf.Fib.go/0", "--out", out], env: [{"MIX_ENV", "test"}])
  end

  def mana_compile(args, opts) do
    System.get_env("MANA_BIN") || raise "MANA_BIN not set"
    out = args |> Enum.drop_while(&(&1 != "--out")) |> Enum.at(1)
    if out, do: File.rm(Path.join(out, "app"))
    {log, status} = System.cmd("mix", ["mana.compile" | args], [stderr_to_stdout: true] ++ opts)
    if status != 0, do: raise("mana.compile failed:\n#{log}")
  end

  # The lines that differ. ExUnit does not show the values of an assertion that
  # has a message.
  def diff(native, beam) do
    List.myers_difference(String.split(native, "\n"), String.split(beam, "\n"))
    |> Enum.flat_map(fn
      {:eq, _} -> []
      {:del, lines} -> Enum.map(lines, &("native: " <> &1))
      {:ins, lines} -> Enum.map(lines, &("BEAM:   " <> &1))
    end)
    |> Enum.take(40)
    |> Enum.join("\n")
  end

  # Oracle: the same module in a fresh BEAM OS process, with all dep ebins on the path.
  def run_on_beam(module, opts \\ []) do
    ebins = Path.wildcard(Path.join(Mix.Project.build_path(), "lib/*/ebin"))
    System.cmd("elixir", Enum.flat_map(ebins, &["-pa", &1]) ++ ["-e", "#{module}.go()"], opts)
  end
end

Conformance.compile_project()
ExUnit.start(max_cases: System.schedulers_online())
