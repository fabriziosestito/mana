defmodule BootApp.Entry do
  @moduledoc "A program with its own entry that starts an application."

  def go, do: BootApp.Entries.run(fn -> Application.ensure_all_started([:boot_dep]) end)
end

defmodule BootApp.DynamicEntry do
  @moduledoc "The program does not name the application that it starts."

  def go do
    app = String.to_atom(System.get_env("BOOT_NAME"))
    BootApp.Entries.run(fn -> Application.ensure_all_started(app) end)
  end
end

defmodule BootApp.Entries do
  @moduledoc false

  def run(start) do
    :logger.set_primary_config(:level, :none)
    IO.inspect(start.())
    IO.puts(BootDep.Server.greet("entry"))
    IO.inspect(Application.spec(:boot_dep, :mod))
    IO.inspect(Application.started_applications() |> Enum.map(&elem(&1, 0)) |> Enum.take(2))
    System.stop(3)
    Process.sleep(:infinity)
  end
end
