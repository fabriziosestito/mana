defmodule Conf.DynModules do
  @moduledoc """
  Calls to Erlang modules that only an atom names: modules of a dependency and
  of OTP.
  """

  def go do
    Application.put_env(:mana_conformance, :parser, :plug_multipart)
    parser = Application.get_env(:mana_conformance, :parser)
    IO.inspect(parser.parse_content_type("text/html; charset=utf-8"))

    for module <- [:queue, :gb_sets, :orddict, :array] do
      IO.inspect({module, module.new()})
    end

    for {module, key} <- [dict: 1, orddict: 3] do
      IO.inspect({module, module.to_list(module.store(key, :value, module.new()))})
    end

    # A file system that ignores the case has a file for this name.
    IO.inspect(Conf.DYNMODULES)

    IO.inspect(run({:sofs, :to_external}, [:sofs.set([2, 1])]))
  end

  defp run({module, function}, args), do: apply(module, function, args)
end
