defmodule Conf.AppEnd do
  @moduledoc """
  The ends of a program with running applications. A test runs every case in
  `cases/0` and compares the output and the exit status.
  """
  @cases ~w(stop stop_status stop_slogan stop_twice stop_inside stop_slow stop_halt
            stop_raise stop_while_starting stop_at_exit call_while_stopping
            sigterm sigterm_twice sigterm_server sigquit
            permanent permanent_normal transient transient_normal temporary
            permanent_fails controller_killed return)

  def cases, do: @cases

  defmodule Callback do
    @moduledoc false
    use Application

    def start(type, {name, workers}) do
      IO.puts("start #{name} #{inspect(type)}")
      if workers == :fail, do: exit(:no_workers)

      children =
        for {worker, index} <- Enum.with_index(workers) do
          %{
            id: index,
            start: {GenServer, :start_link, [Conf.AppEnd.Worker, worker]},
            shutdown: if(worker in [:slow, :calls], do: 50, else: 5000)
          }
        end

      options = [strategy: :one_for_one, name: :"sup_#{name}", max_restarts: 0]
      {:ok, pid} = Supervisor.start_link(children, options)
      {:ok, pid, name}
    end

    def prep_stop(name) do
      alive = is_pid(Process.whereis(:"sup_#{name}"))
      IO.puts("prep_stop #{name} #{alive}")
      name
    end

    def stop(name) do
      alive = is_pid(Process.whereis(:"sup_#{name}"))
      IO.puts("stop #{name} #{alive}")
      if name == :raises, do: raise("boom")
    end
  end

  defmodule Worker do
    @moduledoc false
    use GenServer

    def init(worker) do
      Process.flag(:trap_exit, true)
      {:ok, worker}
    end

    def handle_info(:stop, worker) do
      # The process goes on, and `terminate/2` shows its new state.
      {:noreply, {worker, System.stop(4)}}
    end

    def terminate(reason, worker) do
      IO.puts("terminate #{inspect(worker)} #{inspect(reason)}")

      case worker do
        :slow ->
          Process.sleep(1000)
          IO.puts("not reached")

        :halts ->
          System.halt(6)

        :stops_again ->
          System.stop(8)

        :calls ->
          IO.inspect(Application.stop(:conf_a))
          IO.inspect(Application.start(:conf_nope))
          IO.inspect(Application.get_env(:conf_a, :key))

        _ ->
          :ok
      end
    end
  end

  def go do
    Logger.configure(level: :none)
    run(System.get_env("MANA_CONF_EXIT", "return"))
  end

  defp run("return") do
    System.at_exit(fn status -> IO.puts("at_exit #{status}") end)
    start(:conf_a, [:a])
  end

  defp run("stop") do
    start(:conf_a, [:a1, :a2])
    start(:conf_b, [:b], applications: [:conf_a])
    start(:conf_c, [:c])
    Application.stop(:conf_a)
    start(:conf_a, [:a1, :a2])
    :ok = :init.stop()
    Process.sleep(:infinity)
  end

  defp run("stop_status"), do: stop([:a], fn -> System.stop(3) end)
  defp run("stop_slogan"), do: stop([:a], fn -> System.stop("the end") end)

  defp run("stop_twice") do
    stop([:stops_again], fn ->
      System.stop(3)
      System.stop(5)
    end)
  end

  defp run("stop_inside") do
    start(:conf_a, [:stops])
    [{_, pid, _, _}] = Supervisor.which_children(:sup_conf_a)
    send(pid, :stop)
    Process.sleep(:infinity)
  end

  defp run("stop_slow"), do: stop([:a, :slow, :b], fn -> System.stop(2) end)

  defp run("stop_halt") do
    start(:conf_b, [:b])
    stop([:a, :halts, :b], fn -> System.stop(2) end)
  end

  defp run("stop_raise") do
    start(:conf_a, [:a])
    start(:raises, [:b])
    System.stop(2)
    Process.sleep(:infinity)
  end

  # The controller stops the applications that run. The other master ends with it.
  defp run("stop_while_starting") do
    start(:conf_a, [:a])
    define(:conf_b, {__MODULE__.Stuck, []}, [])
    spawn(fn -> Application.start(:conf_b) end)
    Process.sleep(50)
    System.stop(2)
    Process.sleep(:infinity)
  end

  defp run("stop_at_exit") do
    System.at_exit(fn status -> IO.puts("at_exit #{status}") end)
    stop([:a], fn -> System.stop(2) end)
  end

  defp run("call_while_stopping") do
    Application.put_env(:conf_a, :key, 1)
    stop([:calls], fn -> System.stop(2) end)
  end

  defp run("sigterm"), do: stop([:a], fn -> kill("TERM") end)

  defp run("sigterm_twice") do
    stop([:a, :slow], fn ->
      kill("TERM")
      kill("TERM")
    end)
  end

  # The process erl_signal_server gets the signal if it runs.
  defp run("sigterm_server") do
    {:ok, _} = System.trap_signal(:sigusr2, fn -> :ok end)
    stop([:a], fn -> kill("TERM") end)
  end

  defp run("sigquit"), do: stop([:a], fn -> kill("QUIT") end)
  defp run("permanent"), do: ending(:permanent, :crash)
  defp run("permanent_normal"), do: ending(:permanent, :normal)
  defp run("transient"), do: ending(:transient, :crash)
  defp run("transient_normal"), do: ending(:transient, :normal)
  defp run("temporary"), do: ending(:temporary, :crash)

  defp run("permanent_fails") do
    start(:conf_a, [:a])
    define(:conf_b, {Callback, {:conf_b, :fail}}, [])

    {:error, _} = Application.start(:conf_b, :permanent)
    Process.sleep(:infinity)
  end

  defp run("controller_killed") do
    start(:conf_a, [:a])
    Process.exit(Process.whereis(:application_controller), :kill)
    Process.sleep(:infinity)
  end

  defp stop(workers, f) do
    start(:conf_a, workers)
    f.()
    Process.sleep(:infinity)
  end

  defp ending(type, reason) do
    start(:conf_a, [:a])
    define(:conf_b, {Callback, {:conf_b, [:b]}}, [])
    IO.inspect(Application.start(:conf_b, type))

    case reason do
      :crash ->
        [{_, pid, _, _}] = Supervisor.which_children(:sup_conf_b)
        GenServer.stop(pid, :crash)

      :normal ->
        Supervisor.stop(:sup_conf_b, :normal)
    end

    # The end of the program takes 500 ms.
    if type == :permanent or {type, reason} == {:transient, :crash} do
      Process.sleep(:infinity)
    else
      Process.sleep(100)
      IO.inspect(for {app, _, _} <- Application.started_applications(), app == :conf_a, do: app)
      IO.inspect(List.keymember?(Application.started_applications(), :conf_b, 0))
    end
  end

  defp start(name, workers, props \\ []) do
    define(name, {Callback, {name, workers}}, props)
    :ok = Application.start(name)
  end

  defp define(name, mod, props) do
    with {:error, {:already_loaded, _}} <- :application.load({:application, name, [mod: mod] ++ props}),
         do: :ok
  end

  defp kill(name) do
    {_, 0} = System.cmd("kill", ["-" <> name, System.pid()])
  end

  defmodule Stuck do
    @moduledoc false
    def start(_, _) do
      IO.puts("stuck")
      Process.sleep(:infinity)
    end
  end
end
