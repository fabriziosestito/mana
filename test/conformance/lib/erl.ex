defmodule Conf.Erl do
  @moduledoc """
  Constructs that only Erlang source can express. The code is in
  src/conf_erl.erl.
  """

  def go do
    :conf_erl.booleans()
    :conf_erl.map_generators()
    :conf_erl.comprehensions()
    :conf_erl.zip_generators()
    :conf_erl.value_lists()
    :conf_erl.invalid_raises()
    :conf_erl.invalid_tests()
    :conf_erl.shifts()
    :conf_erl.map_arguments()
    :ok
  end
end
