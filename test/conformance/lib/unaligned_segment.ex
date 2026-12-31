defmodule UnalignedSegment do
  @moduledoc false

  def main do
    bits = "SEGMENT_BITS" |> System.get_env() |> String.to_integer()

    case System.get_env("SEGMENT_MODE") do
      "match" ->
        case <<1, 2, 3>> do
          <<x::size(^bits), rest::bitstring>> -> IO.inspect({x, rest})
          _ -> IO.puts("no match")
        end

      "build" ->
        IO.inspect(<<3::size(bits), 0::size(bits)>>)
    end
  end
end
