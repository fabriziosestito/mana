defmodule Conf.SegmentSize do
  @moduledoc """
  The size of a segment in a binary that the program builds.
  """

  import Bitwise

  def go do
    bin = <<1, 2, 3>>

    sizes = [
      -1,
      0,
      2,
      3,
      4,
      1 <<< 40,
      1 <<< 54,
      1 <<< 55,
      1 <<< 57,
      1 <<< 60,
      1 <<< 70,
      -(1 <<< 70),
      :a,
      1.0
    ]

    for size <- sizes do
      IO.inspect({size, attempt(fn -> <<bin::binary-size(size)>> end)})
      IO.inspect({size, attempt(fn -> <<0, bin::binary-size(size), 1>> end)})
    end

    for size <- [-1, 0, 1, 2, 9, 1 <<< 57, 1 <<< 70, :a] do
      IO.inspect({size, attempt(fn -> <<7::size(size)-unit(8)>> end)})
    end

    IO.inspect(attempt(fn -> <<:x::binary-size(length([1]))>> end))
    IO.inspect(attempt(fn -> <<:x::size(length([8]))-unit(8)>> end))
    IO.inspect(:erlang.yield())
  end

  defp attempt(fun) do
    fun.()
  catch
    class, reason -> {class, reason}
  end
end
