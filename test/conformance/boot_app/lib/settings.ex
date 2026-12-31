defmodule BootApp.Settings do
  @moduledoc "Prints the values of the configuration files."

  # Only the configuration names this module.
  defmodule Named do
    @moduledoc false
    def run(x), do: {:named, x}
  end

  def go do
    settings = Application.fetch_env!(:boot_app, __MODULE__)
    IO.inspect(Enum.sort(Keyword.drop(settings, [:regex])), limit: :infinity)
    IO.inspect(Regex.run(settings[:regex], "xABBz"))
    IO.inspect(settings[:upcase].("abc"))
    IO.inspect(settings[:module].run(1))
    IO.inspect(for key <- [:from_config, :same], do: Application.get_env(:boot_app, key))
    IO.inspect(Enum.sort(Application.get_all_env(:boot_settings)))
    IO.inspect(Enum.sort(Application.get_all_env(:boot_ghost)))
    IO.inspect(Application.get_env(:iex, :history_size))
    IO.inspect(Application.get_env(:boot_dep, :greeting))
  end
end
