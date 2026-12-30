defmodule Conf.TimeUnits do
  @moduledoc """
  Conformance program for the conversion of times. A time before the epoch rounds
  down, not toward zero.
  """

  @units [:second, :millisecond, :microsecond, :nanosecond, :native, 1, 7, 1_000_000]
  @times [0, 1, -1, 999, -999, 1500, -1500, -2000, 123_456_789_012, -123_456_789_012]

  def go do
    for time <- @times, from <- @units do
      IO.inspect({time, from, for(to <- @units, do: System.convert_time_unit(time, from, to))})
    end

    big = 1_000_000_000_000_000_000_000_000_000_000_000_000_000
    IO.inspect(:erlang.convert_time_unit(big + 1, :nanosecond, :second))
    IO.inspect(:erlang.convert_time_unit(-big - 1, :nanosecond, :second))
    IO.inspect(:erlang.convert_time_unit(-big, big, :second))
    IO.inspect(:erlang.convert_time_unit(-5, :milli_seconds, :seconds))

    bad = [{1.5, :second, :second}, {:a, :second, :second}, {1, 0, :second}]
    bad = bad ++ [{1, :second, -1}, {1, :minute, :second}, {1, :second, "s"}]

    for {time, from, to} <- bad do
      IO.inspect(raises(fn -> :erlang.convert_time_unit(time, from, to) end))
    end

    IO.inspect(raises(fn -> :erlang.monotonic_time(0) end))
    IO.inspect(raises(fn -> :erlang.system_time(:minute) end))

    IO.inspect(DateTime.to_unix(~U[1969-12-31 23:59:59.5Z]))
    IO.inspect(DateTime.to_unix(~U[1969-12-31 23:59:58.000001Z], :millisecond))
    IO.inspect(DateTime.from_unix!(-1500, :millisecond))
    IO.inspect(DateTime.diff(~U[1969-12-31 23:59:59.5Z], ~U[1970-01-01 00:00:01Z]))
    IO.inspect(NaiveDateTime.diff(~N[2000-01-01 00:00:00.1], ~N[2000-01-01 00:00:00.9]))
  end

  defp raises(fun) do
    fun.()
  rescue
    error -> error.__struct__
  end
end
