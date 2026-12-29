defmodule Conf.Application do
  @moduledoc """
  The data of the `.app` files, the environment of the applications, and the
  functions that load, start and stop an application.
  """

  defmodule Callback do
    @moduledoc false
    use Application

    def start(type, {:fail, how}) do
      :erlang.display({:start, type, how})

      case how do
        :error -> {:error, :no_way}
        :raise -> :erlang.error(:broken)
        :other -> :strange
      end
    end

    def start(type, arg) do
      :erlang.display({:start, type, arg, :application.get_application(self())})

      child = %{id: :agent, start: {Agent, :start_link, [fn -> arg end, [name: :conf_app_agent]]}}
      children = if arg == :no_agent, do: [], else: [child]
      {:ok, pid} = Supervisor.start_link(children, strategy: :one_for_one)
      if arg == :with_state, do: {:ok, pid, :a_state}, else: {:ok, pid}
    end

    def start_phase(phase, type, args) do
      :erlang.display({:phase, phase, type, args, :application.get_application()})
      if args == :fail, do: {:error, :phase_failed}, else: :ok
    end

    def prep_stop(state) do
      :erlang.display({:prep_stop, state, is_pid(Process.whereis(:conf_app_agent))})
      {:prepared, state}
    end

    def stop(state) do
      :erlang.display({:stop, state, Process.whereis(:conf_app_agent)})
    end
  end

  def go do
    # The first use of the applications, with a name that is no atom.
    show(:name, fn -> :application.start({"no", ["atom"]}) end)

    # The report of the end of an application goes to the logger.
    Logger.configure(level: :none)
    specs()
    dirs()
    env()
    load()
    start()
    callbacks()
    :ok
  end

  defp show(label, f) do
    result =
      try do
        f.()
      rescue
        e -> {:raised, e.__struct__}
      end

    :erlang.display({label, result})
  end

  defp specs do
    keys = [:vsn, :description, :registered, :applications, :included_applications, :mod, :maxT, :id]

    for app <- [:elixir, :stdlib, :kernel, :mana_conformance] do
      Application.load(app)
      show(app, fn -> for key <- keys, do: Application.spec(app, key) end)
      show(app, fn -> Enum.map(Application.spec(app), &elem(&1, 0)) end)
      show(app, fn -> length(Application.spec(app, :modules)) > 5 end)
    end

    show(:spec, fn -> Application.spec(:elixir, :colour) end)
    show(:spec, fn -> {Application.spec(:conf_nope), Application.spec(:conf_nope, :vsn)} end)
    show(:key, fn -> :application.get_key(:vsn) end)
    show(:key, fn -> :application.get_key(:elixir, :maxP) end)
    show(:version, fn -> to_string(Application.spec(:elixir, :vsn)) == System.version() end)

    for of <- [Enum, :lists, :gen_server, __MODULE__, :conf_no_module, self()] do
      name = if is_pid(of), do: :self, else: of
      show(name, fn -> :application.get_application(of) end)
    end

    show(:own, fn -> :application.get_application() end)
  end

  defp dirs do
    for app <- [:elixir, :stdlib, :mana_conformance, :conf_nope] do
      show(app, fn -> File.dir?(Path.join(Application.app_dir(app), "ebin")) end)
      show(app, fn -> String.ends_with?(Application.app_dir(app, "priv"), "/priv") end)
    end

    show(:nope, fn -> :code.lib_dir(:conf_nope) end)
    show(:nope, fn -> :code.priv_dir(:conf_nope) end)

    show(:message, fn ->
      try do
        Application.app_dir(:conf_nope)
      rescue
        e in ArgumentError -> e.message
      end
    end)
  end

  defp env do
    show(:env, fn -> Application.get_all_env(:conf_env) end)
    Application.put_env(:conf_env, :a, 1)
    Application.put_env(:conf_env, :b, [x: {1, "two"}])
    show(:env, fn -> Enum.sort(Application.get_all_env(:conf_env)) end)
    show(:delete, fn -> Application.delete_env(:conf_env, :a) end)
    show(:delete, fn -> Application.delete_env(:conf_env, :never) end)
    show(:fetch, fn -> {Application.fetch_env(:conf_env, :a), Application.fetch_env(:conf_env, :b)} end)
    show(:fetch, fn -> Application.fetch_env!(:conf_env, :a) end)
    show(:all, fn -> Application.put_all_env(conf_env: [c: 3, b: 2], conf_other: [d: 4]) end)
    show(:env, fn -> Enum.sort(Application.get_all_env(:conf_env)) end)
    show(:env, fn -> Application.get_all_env(:conf_other) end)
    show(:elixir, fn -> Keyword.has_key?(Application.get_all_env(:elixir), :time_zone_database) end)
    show(:own, fn -> :application.get_all_env() end)
  end

  defp names(apps), do: Enum.map(apps, &elem(&1, 0))

  defp load do
    base = [:compiler, :elixir, :kernel, :logger, :stdlib]
    loaded = fn -> names(Application.loaded_applications()) end
    started = fn -> names(Application.started_applications()) end
    show(:loaded, fn -> base -- loaded.() end)
    show(:started, fn -> base -- started.() end)
    show(:info, fn -> List.keyfind(Application.loaded_applications(), :stdlib, 0) |> elem(1) end)
    show(:load, fn -> Application.load(:elixir) end)
    show(:load, fn -> Application.load(:conf_nope) end)
    show(:load, fn -> {:crypto in loaded.(), Application.load(:crypto), :crypto in loaded.()} end)
    show(:load, fn -> Application.load(:crypto) end)
    show(:load, fn -> Application.get_env(:crypto, :fips_mode) end)
    show(:unload, fn -> {Application.unload(:crypto), :crypto in loaded.()} end)
    show(:unload, fn -> Application.unload(:crypto) end)
    show(:unload, fn -> Application.get_env(:crypto, :fips_mode) end)
    show(:unload, fn -> Application.unload(:elixir) end)
    show(:unload, fn -> Application.unload(:conf_nope) end)
  end

  defp start do
    show(:start, fn -> Application.start(:elixir) end)
    show(:start, fn -> Application.start(:conf_nope) end)
    show(:ensure, fn -> Application.ensure_started(:elixir) end)
    show(:ensure, fn -> Application.ensure_all_started(:elixir) end)
    show(:ensure, fn -> Application.ensure_all_started(:conf_nope) end)
    show(:start, fn -> Application.start(:public_key) end)
    show(:ensure, fn -> Application.ensure_all_started([:crypto, :public_key]) end)
    show(:ensure, fn -> Application.ensure_all_started([:crypto, :public_key]) end)
    show(:start, fn -> Application.start(:crypto) end)
    show(:started, fn -> Enum.take(names(Application.started_applications()), 3) end)
    show(:stop, fn -> Application.stop(:conf_nope) end)
    for app <- [:public_key, :asn1, :crypto], do: show(:stop, fn -> Application.stop(app) end)
    show(:stop, fn -> Application.stop(:crypto) end)
    show(:type, fn -> Application.start(:crypto, :sometimes) end)
  end

  defp callbacks do
    define = fn name, props ->
      :ok = :application.load({:application, name, props})
    end

    show(:bad, fn -> elem(:application.load({:application, "name", []}), 0) end)
    define.(:conf_lib, description: ~c"A library", vsn: ~c"1.2.3", env: [k: :v])
    show(:lib, fn -> Application.spec(:conf_lib) end)
    show(:lib, fn -> {Application.get_env(:conf_lib, :k), Application.start(:conf_lib)} end)

    deps = [:kernel, :stdlib, :conf_lib]
    define.(:conf_app, vsn: ~c"1", applications: deps, mod: {Callback, :plain})
    show(:app, fn -> Application.ensure_all_started(:conf_app) end)
    show(:app, fn -> Agent.get(:conf_app_agent, & &1) end)
    show(:app, fn -> :application.get_application(Process.whereis(:conf_app_agent)) end)
    show(:app, fn -> Application.start(:conf_app) end)
    show(:app, fn -> Application.unload(:conf_app) end)
    show(:app, fn -> Application.stop(:conf_app) end)
    show(:app, fn -> Process.whereis(:conf_app_agent) end)
    show(:app, fn -> {Application.stop(:conf_app), Application.unload(:conf_app)} end)

    define.(:conf_state, vsn: ~c"1", applications: deps, mod: {Callback, :with_state})
    define.(:conf_top, applications: [:conf_state])
    show(:state, fn -> Application.start(:conf_top) end)
    show(:state, fn -> Application.ensure_all_started(:conf_top) end)
    show(:state, fn -> Application.stop(:conf_state) end)

    for how <- [:error, :raise, :other] do
      name = :"conf_#{how}"
      define.(name, applications: deps, mod: {Callback, {:fail, how}})

      show(how, fn ->
        case Application.start(name) do
          # A binary has no stacktrace.
          {:error, {:bad_return, {mfa, {:EXIT, {reason, _}}}}} -> {:bad_return, mfa, reason}
          other -> other
        end
      end)

      show(how, fn -> name in names(Application.started_applications()) end)
    end

    define.(:conf_needs, applications: [:conf_error])
    show(:needs, fn -> Application.ensure_all_started(:conf_needs) end)
    define.(:conf_optional, applications: [:conf_nope], optional_applications: [:conf_nope])
    show(:optional, fn -> Application.ensure_all_started(:conf_optional) end)
    define.(:conf_missing, applications: [:conf_nope])
    show(:missing, fn -> Application.ensure_all_started(:conf_missing) end)

    # Only one of these starts the application.
    define.(:conf_race, applications: [], mod: {Callback, :race})
    tasks = for _ <- 1..8, do: Task.async(fn -> Application.ensure_all_started(:conf_race) end)
    show(:race, fn ->
      results = Task.await_many(tasks)
      {{:ok, [:conf_race]} in results, Enum.uniq(results) -- [ok: [:conf_race], ok: []]}
    end)

    show(:race, fn -> Application.stop(:conf_race) end)

    masters(define)

    # An application ends with its top supervisor. The supervisor stops its
    # children first, so the callbacks do not see the agent.
    define.(:conf_end, applications: [], mod: {Callback, :ends})
    :ok = Application.start(:conf_end)
    [top | _] = Process.info(Process.whereis(:conf_app_agent))[:dictionary][:"$ancestors"]
    Supervisor.stop(top, :shutdown)
    show(:ended, fn -> ended(:conf_end, 200) end)
  end

  # Every application has a master, which is the group leader of its processes.
  defp masters(define) do
    leader = Process.group_leader()
    define.(:conf_group, applications: [], mod: {Callback, :group})
    :ok = Application.start(:conf_group, :temporary)
    agent = Process.whereis(:conf_app_agent)
    master = :application_controller.get_master(:conf_group)
    show(:master, fn -> Agent.get(agent, fn _ -> Process.group_leader() end) == master end)
    show(:master, fn -> master != leader end)
    show(:master, fn -> :application_controller.get_master(:conf_nope) end)

    {top, module} = :application_master.get_child(master)
    show(:supervisor, fn -> {module, :application.get_supervisor(:conf_group) == {:ok, top}} end)
    show(:supervisor, fn -> :application.get_supervisor(:conf_nope) end)
    show(:output, fn -> Agent.get(agent, fn _ -> IO.puts("from the application") end) end)
    show(:info, fn -> List.keyfind(:application.info()[:running], :conf_group, 0) |> elem(1) == master end)

    # The end of a master ends all processes of the application.
    spawner = fn _ -> spawn(fn -> Process.sleep(:infinity) end) end
    ref = Process.monitor(Agent.get(agent, spawner))
    show(:stop, fn -> Application.stop(:conf_group) end)
    show(:orphan, fn -> receive do: ({:DOWN, ^ref, _, _, reason} -> reason) end)

    phases = [start_phases: [one: 1, two: :x], applications: []]
    define.(:conf_phases, [mod: {Callback, :no_agent}] ++ phases)
    show(:phases, fn -> Application.start(:conf_phases) end)
    show(:phases, fn -> Application.stop(:conf_phases) end)

    fails = [start_phases: [one: 1, two: :fail, three: 3], applications: []]
    define.(:conf_phase_fails, [mod: {Callback, :no_agent}] ++ fails)
    show(:phases, fn -> Application.start(:conf_phase_fails) end)

    # The starter runs the phases of an application and of what it includes.
    define.(:conf_part, mod: {Callback, :part}, start_phases: [two: 2])
    starter = {:application_starter, [Callback, :no_agent]}
    define.(:conf_whole, [mod: starter, included_applications: [:conf_part]] ++ phases)
    show(:whole, fn -> Application.start(:conf_whole) end)
    show(:whole, fn -> Application.start(:conf_part) end)
    show(:whole, fn -> Application.stop(:conf_part) end)
    show(:whole, fn -> Application.stop(:conf_whole) end)
  end

  defp ended(_, 0), do: false

  defp ended(app, n) do
    if app in names(Application.started_applications()) do
      Process.sleep(5)
      ended(app, n - 1)
    else
      true
    end
  end
end
