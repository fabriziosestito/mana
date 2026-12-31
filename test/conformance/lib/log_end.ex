defmodule Conf.LogEnd do
  @moduledoc """
  The logger writes its messages before the program ends, also when a signal ends
  the main process. A test runs every case in `cases/0`.
  """
  require Logger

  @cases ~w(return raise server_cast server_call linked_exit task kill)

  def cases, do: @cases

  # The first line, because the rest has the stacktrace. The pids differ.
  def line(level, message, _time, _metadata) do
    [first | _] = message |> IO.chardata_to_string() |> String.split("\n")
    "[#{level}] #{String.replace(first, ~r/<[\d.]+>/, "<>")}\n"
  end

  def go do
    formatter = Logger.Formatter.new(format: {__MODULE__, :line})
    :ok = :logger.update_handler_config(:default, :formatter, formatter)
    run(System.get_env("MANA_CONF_EXIT", "return"))
  end

  defp run("return"), do: Logger.info("last")

  defp run("raise") do
    Logger.info("before")
    raise "main"
  end

  defp run("server_cast") do
    {:ok, pid} = GenServer.start_link(__MODULE__.Server, 1)
    Logger.info("up")
    GenServer.cast(pid, :raise)
    Process.sleep(5000)
  end

  defp run("server_call") do
    {:ok, pid} = GenServer.start_link(__MODULE__.Server, 1)
    GenServer.call(pid, :raise)
  end

  defp run("linked_exit") do
    spawn_link(fn ->
      for i <- 1..5, do: Logger.info("line #{i}")
      exit(:boom)
    end)

    Process.sleep(5000)
  end

  defp run("task") do
    task =
      Task.async(fn ->
        Logger.info("in the task")
        raise "task"
      end)

    Task.await(task)
  end

  defp run("kill") do
    Logger.info("before")
    Process.exit(self(), :kill)
  end

  defmodule Server do
    use GenServer
    def init(state), do: {:ok, state}
    def handle_cast(:raise, _), do: raise(ArgumentError, "in cast")
    def handle_call(:raise, _, _), do: raise(ArgumentError, "in call")
  end
end
