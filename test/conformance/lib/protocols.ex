defprotocol Conf.Protocols.Area do
  def area(shape)
end

defprotocol Conf.Protocols.Name do
  @fallback_to_any true
  def name(term)
end

defimpl Conf.Protocols.Name, for: Any do
  def name(_), do: :any
end

defmodule Conf.Protocols.Square do
  defstruct [:side]

  defimpl Conf.Protocols.Area do
    def area(s), do: s.side * s.side
  end

  defimpl Conf.Protocols.Name do
    def name(_), do: :square
  end

  defimpl String.Chars do
    def to_string(s), do: "square of #{s.side}"
  end
end

defmodule Conf.Protocols.Circle do
  @derive Conf.Protocols.Name
  defstruct [:radius]
end

defimpl Conf.Protocols.Area, for: Conf.Protocols.Circle do
  def area(c), do: 3 * c.radius * c.radius
end

defimpl Conf.Protocols.Area, for: [Integer, Date] do
  def area(_), do: @for
end

# A protocol of a dependency.
defimpl Plug.Exception, for: Conf.Protocols.Circle do
  def status(_), do: 418
  def actions(_), do: []
end

defmodule Conf.Protocols do
  @moduledoc """
  Conformance program for the protocols of the project and of its
  dependencies. No code here names an implementation module, so the compiler
  must find them.
  """

  alias Conf.Protocols.{Area, Circle, Name, Square}

  def go do
    for term <- [%Square{side: 3}, %Circle{radius: 2}, 7, ~D[2024-01-01], "text", %{}] do
      IO.inspect(attempt(fn -> Area.area(term) end))
      IO.inspect(attempt(fn -> Name.name(term) end))
      IO.inspect(attempt(fn -> to_string(term) end))
      IO.inspect(attempt(fn -> Plug.Exception.status(term) end))
      IO.inspect({Area.impl_for(term), Name.impl_for(term)})
    end
  end

  defp attempt(f) do
    f.()
  rescue
    e -> e.__struct__
  end
end
