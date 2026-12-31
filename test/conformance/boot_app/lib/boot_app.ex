defmodule BootApp do
  @moduledoc """
  An application that `--app` boots. `BOOT_MODE` tells how it ends.
  """
  use Application

  def start(type, args) do
    IO.puts("start #{inspect({type, args})}")
    env = for key <- [:from_file, :from_config], do: Application.get_env(:boot_app, key)
    IO.inspect({env, :application.get_application(), Process.info(self())[:group_leader] == Process.group_leader()})
    IO.puts(BootDep.Server.greet("app"))

    case mode() do
      "error" -> {:error, :no_way}
      "raises" -> raise "boom"
      "bad_return" -> :strange
      mode -> start_link(mode)
    end
  end

  defp start_link(mode) do
    options = [strategy: :one_for_one, max_restarts: 0, name: BootApp.Supervisor]

    with {:ok, pid} <- Supervisor.start_link([{BootApp.Worker, mode}], options),
         do: {:ok, pid, {:state, mode}}
  end

  def start_phase(phase, type, args) do
    IO.puts("phase #{inspect({phase, type, args})}")
    if phase == :second, do: BootApp.Worker.run()
    if mode() == "phase_fails", do: {:error, phase}, else: :ok
  end

  def prep_stop(state) do
    IO.puts("prep_stop #{inspect({state, is_pid(Process.whereis(BootApp.Supervisor))})}")
    {:prepared, state}
  end

  def stop(state) do
    IO.puts("stop #{inspect({state, Process.whereis(BootApp.Supervisor)})}")
  end

  defp mode, do: Application.get_env(:boot_app, :from_runtime)
end

defmodule BootApp.Worker do
  @moduledoc false
  use GenServer

  def start_link(mode), do: GenServer.start_link(__MODULE__, mode, name: __MODULE__)
  def run, do: GenServer.cast(__MODULE__, :run)

  def init("child_fails"), do: {:stop, :no_child}

  def init(mode) do
    Process.flag(:trap_exit, true)
    {:ok, mode}
  end

  def handle_cast(:run, mode) do
    # The boot reports after the last phase.
    Process.send_after(self(), :act, 200)
    {:noreply, mode}
  end

  def handle_info(:act, mode) do
    result = act(mode)
    {:noreply, if(mode == "stop_inside", do: {mode, result}, else: mode)}
  end

  def terminate(reason, state) do
    IO.puts("terminate #{inspect({reason, state})}")
  end

  defp act("stop_inside"), do: System.stop(4)

  defp act("restart") do
    spawn(fn ->
      # The group leader of the application ends with it.
      {_, leader} = Process.info(Process.whereis(:application_controller), :group_leader)
      Process.group_leader(self(), leader)
      IO.inspect(Application.stop(:boot_app))
      IO.inspect(Application.stop(:boot_dep))
      IO.inspect(Application.ensure_all_started(:boot_dep))
      IO.inspect(BootDep.Server.greet("again"))
      System.stop()
    end)
  end

  defp act("permanent_ends"), do: spawn(fn -> Supervisor.stop(BootApp.Supervisor, :normal) end)
  defp act("sigterm"), do: kill("TERM")
  defp act("sigquit"), do: kill("QUIT")
  defp act("halt"), do: System.halt(5)
  defp act("stop_status"), do: System.stop(3)
  defp act("stop"), do: :init.stop()

  defp kill(name), do: spawn(fn -> System.cmd("kill", ["-" <> name, System.pid()]) end)
end
