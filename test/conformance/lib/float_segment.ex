defmodule Conf.FloatSegment do
  @moduledoc """
  Conformance program for float segments in binaries.
  """

  import Bitwise

  @values [0.0, -0.0, 1.5, -2.25, 0.1, 3, -7, 1 <<< 60, (1 <<< 53) + 1, (1 <<< 63) + 1025] ++
            [65_504, 65_519, 65_520.0, 1.0e39, -1.0e300, 3.4028235e38, 1.0e-320, 1.0e-45] ++
            [2.0e-8, 3.0e-8, 1.00048828125, 1.0004882812509095, -(1 <<< 200), 1 <<< 1030] ++
            [:a, "1.0"]

  def go do
    for x <- @values do
      IO.inspect({x, for(build <- builders(), do: attempt(fn -> build.(x) end))})
    end

    for size <- [0, 1, 2, 4, 8, 16, 17, 32, 64, 128, -1, :a, 1.0, 1 <<< 60, 1 <<< 70, -(1 <<< 70)] do
      IO.inspect({size, attempt(fn -> <<1.5::float-size(size)>> end)})
      IO.inspect({size, attempt(fn -> <<7, 3::float-little-size(size)-unit(8), 9>> end)})
    end

    binaries = [
      <<1.5::float, 1>>,
      <<1.5::float-32, 2>>,
      <<1.5::float-16>>,
      <<-0.0::float, "x">>,
      <<0x7FF8000000000000::64, 1>>,
      <<0x7FF0000000000000::64, 2>>,
      <<0xFFF0000000000000::64, 3>>,
      <<0::48, 0xF07F::16, 4>>,
      <<0x7FC00000::32, 5>>,
      <<0xFF800000::32, 6>>,
      <<0x7E00::16, 7>>,
      <<0xFC00::16, 8>>,
      <<0x0001::16, 0x8000::16, 0x0000_0001::32>>,
      <<>>,
      "abc"
    ]

    for bin <- binaries do
      IO.inspect({bin, big(bin), little(bin), native(bin)})
      IO.inspect({bin, skip(bin), exact(bin), literal(bin), two(bin)})
      IO.inspect({bin, for(size <- [0, 2, 4, 8, 16, 32, 64, 65, -1, :a], do: sized(bin, size))})
    end

    # A size from the same pattern, and a value that survives a collection.
    <<size, x::float-size(size), tail::binary>> = <<32, 2.5::float-32, "tail">>
    IO.inspect({size, x, tail})
    floats = for i <- 1..5_000, do: i / 7
    packed = for x <- floats, into: <<>>, do: <<x::float-little>>
    IO.inspect({byte_size(packed), unpack(packed, []) == floats})
    IO.inspect(:conf_segments.floats(<<63, 192, 0, 0>>, 1.5))
    IO.inspect(for <<(x::float-16 <- <<1.0::float-16, 2.0::float-16, 0.5::float-16>>)>>, do: x)
  end

  defp builders do
    [
      fn x -> <<x::float>> end,
      fn x -> <<x::float-32>> end,
      fn x -> <<x::float-16>> end,
      fn x -> <<x::float-little>> end,
      fn x -> <<1, x::float-32-little, 2>> end,
      fn x -> <<x::float-16-little, "é"::utf8, x::float-16-native>> end
    ]
  end

  defp unpack(<<x::float-little, rest::binary>>, acc), do: unpack(rest, [x | acc])
  defp unpack(<<>>, acc), do: Enum.reverse(acc)

  defp big(<<x::float, rest::binary>>), do: {64, x, rest}
  defp big(<<x::float-32, rest::binary>>), do: {32, x, rest}
  defp big(<<x::float-16, rest::binary>>), do: {16, x, rest}
  defp big(_), do: :none

  defp little(<<x::float-little, rest::binary>>), do: {64, x, rest}
  defp little(<<x::float-32-little, rest::binary>>), do: {32, x, rest}
  defp little(<<x::float-16-little, rest::binary>>), do: {16, x, rest}
  defp little(_), do: :none

  defp native(<<x::float-native, _::binary>>), do: x
  defp native(_), do: :none

  defp skip(<<_::float, rest::binary>>), do: {64, rest}
  defp skip(<<_::float-32, rest::binary>>), do: {32, rest}
  defp skip(<<_::float-16, rest::binary>>), do: {16, rest}
  defp skip(_), do: :none

  defp exact(<<x::float-32>>), do: x
  defp exact(<<x::float-16>>), do: x
  defp exact(<<x::float-16, y::float-16, z::float-32>>), do: {x, y, z}
  defp exact(_), do: :none

  defp literal(<<1.5::float, _::binary>>), do: :double
  defp literal(<<1.5::float-32, _::binary>>), do: :single
  defp literal(<<+0.0::float, _::binary>>), do: :zero
  defp literal(_), do: :none

  defp two(<<tag, x::float-16, rest::binary>>), do: {tag, x, rest}
  defp two(_), do: :none

  defp sized(bin, size) do
    case bin do
      <<x::float-size(size), rest::binary>> -> {x, rest}
      <<x::float-little-size(size)-unit(8), rest::binary>> -> {:bytes, x, rest}
      _ -> :none
    end
  end

  defp attempt(fun) do
    fun.()
  catch
    class, reason -> {class, reason}
  end
end
