defmodule Conf.FloatText do
  @moduledoc """
  Conformance program for the limits of floats: overflow in arithmetic, in
  :math, and in conversions, the options of float_to_binary/2, the shortest
  digits, and the syntax of binary_to_float/1 and list_to_float/1.
  """

  def go do
    overflow()
    math()
    decode()
  end

  defp overflow do
    m = id(1.0e308)
    b = Integer.pow(10, id(400))

    show(fn -> m + m end)
    show(fn -> -m - m end)
    show(fn -> m * 10 end)
    show(fn -> m / 0.1 end)
    show(fn -> 1.0 / id(0) end)
    show(fn -> 0.0 / id(0.0) end)
    show(fn -> b * 1.0 end)
    show(fn -> 1.0 + b end)
    show(fn -> 1.0 - b end)
    show(fn -> b / 2 end)
    show(fn -> b / Integer.pow(10, 399) end)
    show(fn -> b / id(0) end)
    show(fn -> :erlang.float(b) end)
    show(fn -> :erlang.float(-b) end)
    show(fn -> :erlang.float(id(:a)) end)
    show(fn -> {1.0 < b, m < b, 1.0 > -b} end)
    show(fn -> Enum.reduce(1..5, 1.0e200, fn _, acc -> acc * acc end) end)
    show(fn -> Integer.pow(2, 1023) * 1.0 end)
    show(fn -> Integer.pow(2, 1024) * 1.0 end)
    show(fn -> (Integer.pow(2, 80) + 12345) / 7 end)
  end

  defp math do
    b = Integer.pow(10, id(400))

    show(fn -> :math.sqrt(id(-1)) end)
    show(fn -> :math.pow(id(10.0), 400) end)
    show(fn -> :math.pow(id(0), -1) end)
    show(fn -> :math.pow(id(-1), 0.5) end)
    show(fn -> :math.pow(id(0), 0) end)
    show(fn -> :math.log(id(0)) end)
    show(fn -> :math.log2(id(0.0)) end)
    show(fn -> :math.log10(id(-3)) end)
    show(fn -> :math.exp(id(1000)) end)
    show(fn -> :math.exp(id(-1000)) end)
    show(fn -> :math.fmod(id(1), 0) end)
    show(fn -> :math.asin(id(2)) end)
    show(fn -> :math.acos(id(2)) end)
    show(fn -> :math.sqrt(b) end)
    show(fn -> :math.floor(b) end)
    show(fn -> :math.atan(b) end)
    show(fn -> :math.atan2(1, b) end)
    show(fn -> :math.pow(2, id(:a)) end)
    show(fn -> :math.atan2(id(:a), 1) end)
    show(fn -> :math.sqrt(id("4")) end)
  end

  defp decode do
    show(fn -> :erlang.binary_to_term(<<131, 70, 0x7FF0000000000000::64>>) end)
    show(fn -> :erlang.binary_to_term(<<131, 70, 0xFFF0000000000000::64>>) end)
    show(fn -> :erlang.binary_to_term(<<131, 70, 0x7FF8000000000000::64>>) end)
    show(fn -> :erlang.binary_to_term(<<131, 108, 0, 0, 0, 1, 70, 0x7FF8000000000001::64, 106>>) end)
    show(fn -> :erlang.binary_to_term(<<131, 70, 0x7FEFFFFFFFFFFFFF::64>>) end)
  end

  defp id(x), do: x

  defp show(f) do
    result =
      try do
        f.()
      catch
        class, reason -> {class, reason}
      end

    :erlang.display(result)
  end
end
