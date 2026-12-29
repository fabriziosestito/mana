defmodule Conf.Env do
  @moduledoc "The environment, the arguments and the OS pid."
  def go do
    IO.inspect(System.get_env("MANA_CONF_VAR"))
    IO.inspect(System.get_env("MANA_CONF_VAR", "default"))
    IO.inspect(System.fetch_env("MANA_CONF_VAR"))
    IO.inspect(System.put_env("MANA_CONF_VAR", "jalapeño 日本"))
    IO.inspect(System.get_env("MANA_CONF_VAR"))
    IO.inspect(System.fetch_env!("MANA_CONF_VAR"))
    IO.inspect(:os.getenv(~c"MANA_CONF_VAR"))
    IO.inspect(System.get_env()["MANA_CONF_VAR"])
    IO.inspect(System.delete_env("MANA_CONF_VAR"))
    IO.inspect(System.fetch_env("MANA_CONF_VAR"))
    IO.inspect(Map.has_key?(System.get_env(), "MANA_CONF_VAR"))

    IO.inspect(System.put_env(%{"MANA_CONF_A" => "1", "MANA_CONF_B" => ""}))
    IO.inspect({System.get_env("MANA_CONF_A"), System.get_env("MANA_CONF_B")})
    IO.inspect(System.put_env([{"MANA_CONF_A", nil}]))
    IO.inspect(System.get_env("MANA_CONF_A"))
    IO.inspect(System.get_env("PATH") == :os.getenv(~c"PATH", ~c"") |> List.to_string())
    IO.inspect(Enum.member?(:os.getenv(), ~c"MANA_CONF_B="))

    for f <- [
          fn -> System.put_env("a=b", "1") end,
          fn -> System.put_env("a", "x\0y") end,
          fn -> :os.getenv(:path) end,
          fn -> :os.putenv(~c"a=b", ~c"1") end,
          fn -> :os.unsetenv("a") end,
          fn -> System.fetch_env!("MANA_CONF_NONE") end
        ] do
      IO.inspect(
        try do
          f.()
        rescue
          e -> e.__struct__
        end
      )
    end

    IO.inspect(System.argv())
    IO.inspect(:init.get_plain_arguments() |> is_list())
    IO.inspect(System.pid() =~ ~r/^[0-9]+$/)
    IO.inspect(System.pid() == List.to_string(:os.getpid()))
  end
end
