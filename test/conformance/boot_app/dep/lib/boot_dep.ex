defmodule BootDep do
  @moduledoc false
  use Application

  def start(type, args) do
    IO.puts("start dep #{inspect({type, args})}")
    children = [{BootDep.Server, Application.get_env(:boot_dep, :greeting)}]
    Supervisor.start_link(children, strategy: :one_for_one)
  end

  def stop(state), do: IO.puts("stop dep #{inspect(state)}")
end

defmodule BootDep.Server do
  @moduledoc false
  use GenServer

  def start_link(greeting), do: GenServer.start_link(__MODULE__, greeting, name: __MODULE__)
  def greet(name), do: GenServer.call(__MODULE__, {:greet, name})

  def init(greeting) do
    Process.flag(:trap_exit, true)
    {:ok, greeting}
  end

  def handle_call({:greet, name}, _from, greeting), do: {:reply, "#{greeting} #{name}", greeting}
  def terminate(reason, _greeting), do: IO.puts("terminate dep #{inspect(reason)}")
end
