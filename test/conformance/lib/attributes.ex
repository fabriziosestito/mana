defmodule Conf.Attributes do
  @moduledoc """
  The attributes that `module_info` returns.
  """

  @behaviour Access
  @vsn "3"
  Module.register_attribute(__MODULE__, :plug_name, persist: true)
  Module.register_attribute(__MODULE__, :hook, persist: true, accumulate: true)
  Module.register_attribute(__MODULE__, :shape, persist: true)
  @plug_name "zed"
  @hook :a
  @hook {:b, [1, 2.5, ~c"text"]}
  @shape {:point, -1, "é"}
  @private :hidden

  def go do
    attributes = __MODULE__.module_info(:attributes)
    IO.inspect(attributes)
    IO.inspect(__MODULE__.module_info()[:attributes] == attributes)
    IO.inspect(Keyword.get_values(attributes, :hook))
    IO.inspect(@private)
    :erlang.garbage_collect()
    IO.inspect(attributes[:shape])
    # The compiler of Erlang adds `vsn`, which manac does not know.
    IO.inspect(Keyword.delete(Conf.Attributes.Plain.module_info(:attributes), :vsn))
  end

  @impl true
  def fetch(_, _), do: :error
  @impl true
  def get_and_update(data, _, _), do: {nil, data}
  @impl true
  def pop(data, _), do: {nil, data}
end

defmodule Conf.Attributes.Plain do
  def hello, do: :world
end
