defmodule Conf.Erl do
  @moduledoc """
  Constructs that only Erlang source can express. The code is in
  src/conf_erl.erl.
  """

  def go do
    :conf_erl.booleans()
    :conf_erl.map_generators()
    :ok
  end
end
