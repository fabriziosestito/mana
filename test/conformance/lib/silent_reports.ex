defmodule SilentReports do
  @moduledoc """
  Many children and tasks that end with an error, in a program without the logger. The
  calls that report them have no function, some of them in tail position. BEAM writes the
  reports to stdout.
  """

  defmodule Worker do
    use GenServer, restart: :temporary

    def start_link(i), do: GenServer.start_link(__MODULE__, i)

    @impl true
    def init(i), do: {:ok, i}

    @impl true
    def handle_cast(:stop, i), do: {:stop, {:failed, i}, i}
  end

  def main do
    {:ok, supervisor} = DynamicSupervisor.start_link(strategy: :one_for_one)

    reasons =
      for i <- 1..2_000 do
        {:ok, pid} = DynamicSupervisor.start_child(supervisor, {Worker, i})
        ref = Process.monitor(pid)
        GenServer.cast(pid, :stop)
        down(ref)
      end

    IO.inspect(reasons == for(i <- 1..2_000, do: {:failed, i}))
    IO.inspect(DynamicSupervisor.count_children(supervisor))

    {:ok, tasks} = Task.Supervisor.start_link()

    messages =
      for i <- 1..3_000 do
        task =
          Task.Supervisor.async_nolink(tasks, fn ->
            list = Enum.map(1..50, &{&1, i})
            raise ArgumentError, "#{length(list)} #{i}"
          end)

        {%ArgumentError{message: message}, _} = down(task.ref)
        message
      end

    IO.inspect(messages == for(i <- 1..3_000, do: "50 #{i}"))
  end

  defp down(ref) do
    receive do
      {:DOWN, ^ref, _, _, reason} -> reason
    end
  end
end
