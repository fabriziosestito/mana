defmodule Conf.SplitPattern do
  @moduledoc """
  Patterns with several segments whose sizes are in the binary itself.
  """

  def go do
    for binary <- [
          <<4::4, 9::4, 4::4, 5::4, 1, 2, 3, 4>>,
          <<4::4, 9::4, 4::4, 5::4, 7, 8>>,
          <<4::4, 5::4, 4::4, 5::4, 5, 0>>,
          <<8::4, 200, 4::4, 0::4, 4::4>>,
          <<4, 9::4, 3, 5::3, 2, 1::2, 0::7, 8>>,
          <<8, 9, 8, 5, 8, 7, 1>>,
          <<1::4, 1::1, 2::4, 2::2, 3::4, 3::3, 4::4, 4::4, 0::6>>,
          <<1, "a", 1, "b", 1, "c">>,
          <<1, "a", 1, "b", 1, "c", 1, "d">>,
          <<1, "a", 1, 4::4, 9::4, 4::4, 3::4>>,
          <<1, 2>>,
          <<255>>,
          <<>>
        ] do
      IO.inspect(:conf_split.all(binary), limit: :infinity)
      IO.inspect({head(binary), matched(binary), chosen(binary, binary)})
    end
  end

  defp head(<<n::4, x::size(n), m::4, y::size(m), rest::binary>>), do: {n, x, m, y, rest}
  defp head(_), do: :no

  defp matched(binary) do
    with <<n::4, x::size(n), m::4, y::size(m), rest::binary>> <- binary, do: {n, x, m, y, rest}
  end

  defp chosen(<<n::4, x::size(n), rest::binary>>, <<m::4, y::size(m), _::binary>>) when x > 1,
    do: {n, x, m, y, rest}

  defp chosen(_, <<m, value::binary-size(m), k, _::binary-size(k), rest::binary>>),
    do: {value, k, rest}

  defp chosen(_, _), do: :no
end
