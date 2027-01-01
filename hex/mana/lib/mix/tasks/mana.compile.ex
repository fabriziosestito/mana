defmodule Mix.Tasks.Mana.Compile do
  @shortdoc "Compile this project to a native binary with manac"

  @moduledoc """
  Compile this Mix project to a native binary with the mana compiler.

      mix mana.compile --entry Mod.fun/0 [--out DIR] [--bin PATH] [--logger] [--no-compile]
      mix mana.compile --app [--out DIR] [--bin PATH] [--no-logger] [--no-compile]

  The entry must be a zero-arity function. The binary runs this function and
  exits. The task accepts these entry formats: `Mod.fun/0`, `Nested.Mod.fun/0`,
  and `mod:fun/0` (Erlang style, the module name is used as written).

  `--app` boots the project like a release. A generated `Mana.AppBoot` module
  starts the applications in dependency order. Then it parks (see `Mana.Boot`).

  Both builds contain the values of `config/config.exs` and the code of
  `config/runtime.exs`, which runs before the entry function.

  A program contains the logger if its code or a dependency uses `Logger` or
  `:logger`, and in an `--app` build. Without it, the reports of OTP about crashes
  and supervisors get lost. `--logger` keeps it in an `--entry` build, and
  `--no-logger` drops it from an `--app` build that does not use it.

  `--no-compile` uses the beams of the last `mix mana.compile`. Concurrent
  builds of one project need it, because Mix rewrites the consolidated protocols
  at each compilation.

  The standard library and the Hex dependencies arrive through the chase
  loop: the task pulls every module that `manac` reports as missing, dumps
  its Core Erlang, and compiles again. A manifest records the final module
  list, so the next build runs in one pass.

  Output goes to `_mana/` by default. It holds the final binary `_mana/app`.
  The extracted `.core` files of the project and its dependencies are in
  `mana_cores/` of the build directory.
  """

  use Mix.Task

  @switches [
    entry: :string,
    out: :string,
    bin: :string,
    app: :boolean,
    logger: :boolean,
    compile: :boolean
  ]

  @impl true
  def run(argv) do
    {opts, _argv, _errors} = OptionParser.parse(argv, switches: @switches)

    if Mix.Project.umbrella?() do
      Mix.raise("mix mana.compile runs in one application of an umbrella project, not in its root")
    end

    Application.put_env(:phoenix, :plug_init_mode, :compile)

    compile? = Keyword.get(opts, :compile, true)
    no_compile = if compile?, do: [], else: ["--no-compile"]
    Mix.Task.run("loadpaths", ["--no-validate-compile-env" | no_compile])
    # This task adds the paths of the applications of OTP.
    unless compile? do
      Mix.Task.run("compile.all", ["--no-validate-compile-env" | no_compile])
    end

    Mana.Boot.scrub_compile_env!()
    if compile?, do: compile_project()

    if opts[:app] && opts[:entry] do
      Mix.raise("--app and --entry are mutually exclusive")
    end

    out = Path.expand(opts[:out] || "_mana")
    File.mkdir_p!(out)

    beams = Path.wildcard(Path.join(Mix.Project.compile_path(), "*.beam"))

    if beams == [] do
      Mix.raise("no compiled modules under #{Mix.Project.compile_path()}")
    end

    {mod, fun, arity, beams} =
      if opts[:app] do
        boot_beam = Mana.Boot.generate!(out)
        {Mana.AppBoot, :main, 0, beams ++ [boot_beam]}
      else
        {mod, fun, arity} = resolve_entry!(opts[:entry])
        entry_beam = Path.join(Mix.Project.compile_path(), "#{mod}.beam")

        unless entry_beam in beams do
          Mix.raise("no compiled module #{inspect(mod)} at #{entry_beam}")
        end

        unless Code.ensure_loaded?(mod) and function_exported?(mod, fun, arity) do
          Mix.raise("undefined entry function #{Exception.format_mfa(mod, fun, arity)}")
        end

        {mod, fun, arity, beams}
      end

    config = Mana.Boot.config()
    applications = Mana.Boot.generate_applications!(out, config)
    config_beam = Mana.Boot.generate_config!(out, config, opts[:app] == true)
    protocols = consolidated_dir!(out)

    cores =
      for beam <- beams do
        dump(consolidated(beam, protocols), out)
      end

    generated = if config_beam, do: [applications, dump(config_beam, out)], else: [applications]
    cores = cores ++ generated

    path_dep_mods =
      for {dep_app, dep_path} <- Mix.Project.deps_paths(),
          not String.starts_with?(Path.expand(dep_path), Path.expand(Mix.Project.deps_path())),
          beam <-
            Path.wildcard(Path.join(Mix.Project.build_path(), "lib/#{dep_app}/ebin/*.beam")),
          uniq: true,
          do: Path.basename(beam, ".beam")

    own_mods = Enum.map(beams, &Path.basename(&1, ".beam"))

    seed_args =
      (own_mods ++ path_dep_mods)
      |> Enum.uniq()
      |> Enum.reject(&String.contains?(&1, "Elixir.Mix."))
      |> Enum.flat_map(&["--seed-exports", &1])

    # `Mana.Config` holds the code of `config/runtime.exs`.
    project_args =
      Enum.flat_map(["#{Mana.Config}" | project_modules()], &["--project-module", &1])

    manac = Mana.compiler_path(bin: opts[:bin])
    app = Path.join(out, "app")

    {native_args, native_mods} = build_native_deps!(out)

    {cut_out, 0} = System.cmd(manac, ["--print-bif-modules"])
    cut = MapSet.union(MapSet.new(String.split(cut_out, "\n", trim: true)), native_mods)

    have = MapSet.new(cores, &core_module/1)

    manifest = read_manifest(out)

    {cores, have} =
      Enum.reduce(manifest, {cores, have}, fn core, {cs, hv} ->
        m = core_module(core)

        cond do
          MapSet.member?(hv, m) or not File.exists?(core) ->
            {cs, hv}

          beam = dumped_from(core) ->
            if File.exists?(beam) do
              # The last build can have had no consolidated protocols.
              core = dump(consolidated(beam, protocols), out)
              {cs ++ [core], MapSet.put(hv, m)}
            else
              {cs, hv}
            end

          true ->
            {cs, hv}
        end
      end)

    logger = if Keyword.get(opts, :logger, opts[:app] == true), do: ["--logger"], else: []
    flags = native_args ++ seed_args ++ project_args ++ logger
    # The manifest of the last build is most often complete.
    mode = if manifest == [], do: :discover, else: :compile
    compile_loop(mode, manac, mod, fun, arity, app, cores, out, MapSet.new(), 400, flags, cut, have)
  end

  # The modules of the project and of its dependencies.
  defp project_modules do
    for beam <- Path.wildcard(Path.join(Mix.Project.build_path(), "lib/*/ebin/*.beam")),
        uniq: true,
        do: Path.basename(beam, ".beam")
  end

  defp compile_project do
    # The staleness checks of Mix compare compile_env against the CONFIG
    # FILES, not against put_env at run time. So beams compiled before these
    # overrides keep the old semantics.
    marker = Path.join(Mix.Project.build_path(), "mana_init_mode")
    stamp = "plug_init_mode=compile scrub=v1"

    # The lock covers the check too. Otherwise concurrent builds all force a
    # compilation, and each one deletes the beams that the others read.
    Mix.Project.with_build_lock(fn ->
      if File.read(marker) == {:ok, stamp} and marker_fresh?(marker) do
        Mix.Task.run("compile", ["--no-validate-compile-env"])
      else
        Mix.Task.run("compile", ["--force", "--no-validate-compile-env"])
        File.write!(marker, stamp)
      end
    end)
  end

  defp build_native_deps!(out) do
    entries =
      for {dep_app, dep_path} <- Mix.Project.deps_paths(),
          pkg <- native_packages(dep_app, dep_path) do
        pkg
      end

    if entries == [] do
      {[], MapSet.new()}
    else
      {libs, lines, mods} =
        Enum.reduce(entries, {[], [], []}, fn %{module: mod, src: src, dep_path: dp},
                                              {libs, lines, mods} ->
          lib = build_native_crate!(Path.join(dp, src), mod, out)

          fn_lines =
            for {fun, ar} <- native_exports(mod) do
              "#{mod} #{fun} #{ar} #{mod}_#{fun}_#{ar} 1 1"
            end

          {[lib | libs], fn_lines ++ lines, [mod | mods]}
        end)

      manifest = Path.join(out, "_manac_native.manifest")
      File.write!(manifest, Enum.join(lines, "\n") <> "\n")

      args = ["--native-manifest", manifest] ++ Enum.flat_map(libs, &["--native-obj", &1])
      {args, MapSet.new(mods)}
    end
  end

  defp native_packages(dep_app, dep_path) do
    mix_exs = Path.join(dep_path, "mix.exs")

    if File.exists?(mix_exs) do
      try do
        Mix.Project.in_project(dep_app, dep_path, fn _ ->
          case Keyword.get(Mix.Project.config(), :mana_native) do
            nil ->
              []

            opts ->
              for {name, attrs} <- Keyword.get(opts, :packages, []) do
                %{
                  module: Keyword.fetch!(attrs, :module),
                  src: Keyword.get(attrs, :src, Path.join("native", Atom.to_string(name))),
                  dep_path: dep_path
                }
              end
          end
        end)
      rescue
        _ -> []
      end
    else
      []
    end
  end

  defp build_native_crate!(crate_dir, mod, out) do
    unless File.dir?(crate_dir) do
      Mix.raise("native crate dir missing: #{crate_dir}")
    end

    Mix.shell().info("==> cargo build --release (native #{mod}) in #{crate_dir}")

    # cargo replaces the library also if nothing has changed. So a concurrent
    # build must not link the original.
    Mix.Project.with_build_lock(fn ->
      {output, status} =
        System.cmd("cargo", ["build", "--release"], cd: crate_dir, stderr_to_stdout: true)

      if status != 0, do: Mix.raise("cargo build failed for #{crate_dir}:\n#{output}")

      lib = Path.join([crate_dir, "target", "release", "lib#{mod}.a"])
      unless File.exists?(lib), do: Mix.raise("native static lib not found: #{lib}")
      copy = Path.join(out, Path.basename(lib))
      File.cp!(lib, copy)
      copy
    end)
  end

  defp native_exports(mod) do
    m = String.to_atom(mod)
    Code.ensure_loaded(m)

    m.module_info(:exports)
    |> Enum.reject(fn {fun, _ar} ->
      s = Atom.to_string(fun)
      fun in [:module_info, :__info__, :__mana_native__] or String.starts_with?(s, "__")
    end)
  end

  # Code for an incomplete set of modules is useless, because a new module changes
  # what the others reach. So `:discover` finds the modules first.
  defp compile_loop(mode, manac, mod, fun, arity, app, cores, out, tried, fuel, flags, cut, have) do
    report = Path.join(out, "missing")
    # A manac run that fails early writes no report.
    File.rm(report)
    # An earlier pass can leave a binary. It must not look like the result.
    File.rm(app)

    args =
      ["--entry", "#{mod}:#{fun}/#{arity}", "-o", app, "--missing-report", report] ++
        if(mode == :discover, do: ["--discover"], else: []) ++ flags ++ cores

    t0 = System.monotonic_time(:millisecond)
    {output, status} = System.cmd(manac, args, stderr_to_stdout: true)
    {called, dynamic, modules, atoms, calls} = read_missing_report(report)
    known? = &(MapSet.member?(tried, &1) or MapSet.member?(have, &1))
    missing = called |> Enum.map(&elem(&1, 0)) |> Enum.reject(known?)

    if System.get_env("MANA_DEBUG_LOOP") do
      ms = System.monotonic_time(:millisecond) - t0
      chars = Enum.count(cores, &String.contains?(&1, "Chars.Integer"))
      time = Enum.find(String.split(output, "\n"), &String.starts_with?(&1, "manac: time:"))

      IO.puts(
        "mana-loop: #{mode} status=#{status} cores=#{length(cores)} chars_int=#{chars} fuel=#{fuel} ms=#{ms}#{if time, do: " | " <> time, else: ""}"
      )
    end

    cond do
      status == 0 ->
        skip? = &(known?.(&1) or MapSet.member?(cut, &1))
        reached = Enum.filter(atoms, &(not skip?.(&1) and otp_target?(&1, calls)))
        named = Enum.filter(modules, &(not skip?.(&1) and Map.has_key?(otp_beams(), &1)))
        candidates = Enum.uniq(Enum.reject(dynamic, known?) ++ missing ++ named ++ reached)

        {pulled, tried, have} = pull_all(candidates, out, cut, tried, have, " (dynamic)")

        if mode == :compile and (pulled == [] or fuel == 0) do
          print_warnings(output, cut)

          cond do
            called == [] ->
              :ok

            System.get_env("MANA_DEBUG_LOOP") ->
              for {m, caller} <- called do
                IO.puts("mana: #{m} (called by #{caller}) is not compiled")
              end

            true ->
              IO.puts(
                "mana: #{length(called)} referenced modules are not compiled " <>
                  "(dead call sites — an error if ever reached; MANA_DEBUG_LOOP=1 lists them)"
              )
          end

          write_manifest(out, cores)
          :ok
        else
          compile_loop(
            if(pulled == [] or fuel == 0, do: :compile, else: :discover),
            manac,
            mod,
            fun,
            arity,
            app,
            pulled ++ cores,
            out,
            tried,
            max(fuel - 1, 0),
            flags,
            cut,
            have
          )
        end

      fuel == 0 ->
        IO.write(output)
        Mix.raise("manac failed (exit #{status}). The dependency chase gave up.")

      missing != [] ->
        {pulled, tried, have} = pull_all(missing, out, cut, tried, have, "")

        if pulled == [] do
          IO.write(output)
          Mix.raise("manac failed (exit #{status}). See the output above.")
        end

        compile_loop(
          :discover,
          manac,
          mod,
          fun,
          arity,
          app,
          pulled ++ cores,
          out,
          tried,
          fuel - 1,
          flags,
          cut,
          have
        )

      true ->
        IO.write(output)
        Mix.raise("manac failed (exit #{status})")
    end
  end

  # A stub in OTP or Elixir is seldom reached, and there are many. A stub in the
  # project or in a dependency is worth a line.
  defp print_warnings(output, cut) do
    ours? = fn line ->
      with [_, mod] <- Regex.run(~r/^manac: warning: ([^\s:]+).* stubbed/, line),
           {:ok, beam} <- locate_beam(mod, cut) do
        String.starts_with?(beam, Mix.Project.build_path())
      else
        _ -> not String.contains?(line, " stubbed (unsupported: ")
      end
    end

    lines = String.split(output, "\n", trim: true)
    verbose? = System.get_env("MANA_DEBUG_LOOP") != nil
    {shown, hidden} = Enum.split_with(lines, &(verbose? or ours?.(&1)))
    Enum.each(shown, &IO.puts/1)

    if hidden != [] do
      IO.puts(
        "mana: #{length(hidden)} functions of OTP and Elixir are stubbed " <>
          "(an error if ever reached; MANA_DEBUG_LOOP=1 lists them)"
      )
    end
  end

  defp pull_all(mods, out, cut, tried, have, tag) do
    expanded =
      mods
      |> Enum.flat_map(fn m ->
        case locate_beam(m, cut) do
          {:ok, beam} -> [m | MapSet.to_list(Mana.Closure.modules([beam], cut))]
          :error -> [m]
        end
      end)
      |> Enum.uniq()
      |> Enum.reject(
        &(MapSet.member?(have, &1) or (&1 not in mods and MapSet.member?(tried, &1)))
      )

    pulled =
      for m <- expanded, {:ok, core} <- [locate_and_dump(m, out, cut)] do
        Mix.shell().info("mana: pulling in #{m}#{tag}")
        {m, core}
      end

    tried = Enum.reduce(mods ++ expanded, tried, &MapSet.put(&2, &1))
    have = Enum.reduce(pulled, have, fn {m, _}, h -> MapSet.put(h, m) end)
    {Enum.map(pulled, &elem(&1, 1)), tried, have}
  end

  defp read_missing_report(path) do
    lines =
      case File.read(path) do
        {:ok, text} -> text |> String.split("\n", trim: true) |> Enum.map(&String.split(&1, "\t"))
        {:error, :enoent} -> []
      end

    {
      for(["called", m, caller] <- lines, do: {m, caller}),
      for(["dynamic", m] <- lines, do: m),
      for(["module", m] <- lines, do: m),
      for(["atom", a] <- lines, do: a),
      for(["call", f, a] <- lines, into: MapSet.new(), do: {f, String.to_integer(a)})
    }
  end

  # Whether an atom names a module of OTP that exports a function of `calls`.
  # Many atoms name one by chance, such as `array` or `user`.
  defp otp_target?(atom, calls) do
    with {:ok, beam} <- Map.fetch(otp_beams(), atom),
         {:ok, {_, [exports: exports]}} <-
           :beam_lib.chunks(String.to_charlist(beam), [:exports]) do
      Enum.any?(exports, fn {f, a} -> MapSet.member?(calls, {Atom.to_string(f), a}) end)
    else
      _ -> false
    end
  end

  defp otp_beams do
    with nil <- Process.get(:mana_otp_beams) do
      lib = List.to_string(:code.lib_dir())

      beams =
        for dir <- :code.get_path(),
            dir = List.to_string(dir),
            String.starts_with?(dir, lib),
            beam <- Path.wildcard(Path.join(dir, "*.beam")),
            module = Path.basename(beam, ".beam"),
            not String.starts_with?(module, "Elixir."),
            into: %{},
            do: {module, beam}

      Process.put(:mana_otp_beams, beams)
      beams
    end
  end

  defp locate_and_dump(module, out, cut) do
    case locate_beam(module, cut) do
      {:ok, beam} ->
        {:ok, dump(consolidated(beam, consolidated_dir(out)), out)}

      :error ->
        :error
    end
  end

  # Reachability finds the implementations of a protocol only in the
  # consolidated module, because no other code names them.
  defp consolidated(beam, dir) do
    path = Path.join(dir, Path.basename(beam))
    if File.exists?(path), do: path, else: beam
  end

  # Mix removes its directory when the project disables the consolidation.
  defp consolidated_dir(out) do
    dir = Mix.Project.consolidation_path()
    if File.dir?(dir), do: dir, else: Path.join(out, "consolidated")
  end

  defp consolidated_dir!(out) do
    own = Path.join(out, "consolidated")
    dir = consolidated_dir(out)
    # The manifest of the last build can still name the beams in `own`.
    if dir == own, do: consolidate_protocols!(own), else: File.rm_rf!(own)
    dir
  end

  defp consolidate_protocols!(dir) do
    otp = :code.lib_dir()
    paths = Enum.reject(:code.get_path(), &:lists.prefix(otp, &1))
    File.mkdir_p!(dir)

    for protocol <- Protocol.extract_protocols(paths) do
      impls = Protocol.extract_impls(protocol, paths)
      {:ok, binary} = Protocol.consolidate(protocol, impls)
      path = Path.join(dir, "#{protocol}.beam")
      # The core files are stale when the time of the beam file changes.
      if File.read(path) != {:ok, binary}, do: File.write!(path, binary)
    end
  end

  defp locate_beam(module, cut) do
    case :code.which(String.to_atom(module)) do
      # The NIFs of these modules are in the runtime.
      :preloaded when module in ["prim_file", "prim_buffer", "atomics", "counters"] ->
        {:ok, Path.join([:code.lib_dir(:erts), "ebin", module <> ".beam"])}

      # An in-memory module has an empty path.
      [_ | _] = beam_path ->
        beam = List.to_string(beam_path)

        if beam =~ ~r{/(mix|ex_unit|iex)(-[\d.]+)?/ebin/} or not exact_name?(beam) do
          :error
        else
          {:ok, beam}
        end

      # manac asks for a module on its cut list only if it compiles a part of it.
      # The other preloaded modules are NIF stubs.
      :preloaded ->
        beam = Path.join([:code.lib_dir(:erts), "ebin", module <> ".beam"])
        if MapSet.member?(cut, module) and File.exists?(beam), do: {:ok, beam}, else: :error

      _ ->
        :error
    end
  end

  # On a file system that ignores the case, the path for an alias such as
  # `LowCase` can be the file of the module `Lowcase`.
  defp exact_name?(beam) do
    dir = Path.dirname(beam)
    key = {__MODULE__, :names, dir}
    names = Process.get(key) || MapSet.new(File.ls!(dir))
    Process.put(key, names)
    MapSet.member?(names, Path.basename(beam))
  end

  # Builds with other output directories dump the same modules, so the core file
  # of a module is next to its beam, not in `out`.
  defp dump(beam, out) do
    cache =
      cond do
        String.starts_with?(beam, out <> "/") ->
          Path.join(out, "core-cache")

        String.starts_with?(beam, Mix.Project.build_path()) ->
          Path.join(Mix.Project.build_path(), "mana_cores")

        true ->
          shared_cache_dir()
      end

    File.mkdir_p!(cache)
    core = Path.join(cache, Path.basename(beam, ".beam") <> ".core")
    dump_if_stale(beam, core)
    core
  end

  defp dump_if_stale(beam, core) do
    fresh? =
      case {File.stat(core, time: :posix), File.stat(beam, time: :posix)} do
        {{:ok, %{mtime: c}}, {:ok, %{mtime: b}}} -> c >= b and dumped_from(core) == beam
        _ -> false
      end

    unless fresh? do
      # First, because it vouches for the content of the core file.
      File.rm(core <> ".src")
      Mana.CoreDump.dump!(beam, core)
      File.write!(core <> ".src", "#{Mana.CoreDump.format_version()}\n#{beam}")
    end
  end

  defp dumped_from(core) do
    version = Integer.to_string(Mana.CoreDump.format_version())

    with {:ok, content} <- File.read(core <> ".src"),
         [^version, beam] <- String.split(content, "\n", parts: 2) do
      beam
    else
      _ -> nil
    end
  end

  defp core_module(core), do: Path.basename(core, ".core")

  defp manifest_header, do: "mana-manifest v2 #{System.version()}-otp#{System.otp_release()}"

  defp read_manifest(out) do
    case File.read(Path.join(out, "manifest")) do
      {:ok, content} ->
        header = manifest_header()

        case String.split(content, "\n", trim: true) do
          [^header | cores] -> cores
          _ -> []
        end

      _ ->
        []
    end
  end

  defp write_manifest(out, cores) do
    File.write!(
      Path.join(out, "manifest"),
      Enum.join([manifest_header() | Enum.uniq(cores)], "\n") <> "\n"
    )
  end

  defp shared_cache_dir do
    base =
      case System.get_env("MANA_CACHE_DIR") do
        nil -> List.to_string(:filename.basedir(:user_cache, ~c"mana"))
        dir -> dir
      end

    Path.join([base, "cores", "#{System.version()}-otp#{System.otp_release()}"])
  end

  defp marker_fresh?(marker) do
    case File.stat(marker, time: :posix) do
      {:ok, %{mtime: m}} ->
        Path.wildcard(Path.join(Mix.Project.compile_path(), "*.beam"))
        |> Enum.all?(fn beam ->
          case File.stat(beam, time: :posix) do
            {:ok, %{mtime: b}} -> b <= m
            _ -> false
          end
        end)

      _ ->
        false
    end
  end

  defp resolve_entry!(nil) do
    Mix.raise("--entry Mod.fun/0 or --app is required")
  end

  defp resolve_entry!(entry) do
    with [mf, arity_str] <- String.split(entry, "/"),
         {arity, ""} <- Integer.parse(arity_str),
         {:ok, mod, fun} <- split_mod_fun(mf) do
      if arity != 0 do
        Mix.raise("entry function must have arity 0, got #{entry}")
      end

      {mod, fun, arity}
    else
      _ -> Mix.raise("bad --entry #{inspect(entry)}: expected Mod.fun/0")
    end
  end

  defp split_mod_fun(mf) do
    cond do
      String.contains?(mf, ":") ->
        [m, f] = String.split(mf, ":", parts: 2)
        {:ok, String.to_atom(m), String.to_atom(f)}

      String.contains?(mf, ".") ->
        parts = String.split(mf, ".")
        {fun, mods} = List.pop_at(parts, -1)
        {:ok, Module.concat(mods), String.to_atom(fun)}

      true ->
        :error
    end
  end
end
