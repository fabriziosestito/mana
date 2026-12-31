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
    options()
    syntax()
    random(400, 12345)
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

  defp options do
    options = [
      [],
      [decimals: 0],
      [decimals: 2],
      [decimals: 20],
      [decimals: 252],
      [decimals: 253],
      [decimals: 254],
      [decimals: -1],
      [decimals: 1_000_000],
      [scientific: 0],
      [scientific: 3],
      [scientific: 248],
      [scientific: 249],
      [scientific: 250],
      [scientific: -1],
      [{:decimals, 4}, :compact],
      [:compact, {:decimals, 4}],
      [:compact],
      [{:scientific, 5}, :compact],
      [:short],
      [:short, :compact],
      [:short, {:decimals, 2}],
      [{:decimals, 2}, :short],
      [decimals: 2, scientific: 2],
      [scientific: 2, decimals: 2],
      [:foo],
      [decimals: :a],
      [foo: 2],
      [{:decimals, 2, 3}],
      [{:decimals, 2} | :x],
      ["short"],
      :short
    ]

    for x <- [2.5, 3.5, 704.125, -0.5, -0.4, 0.0, -0.0, 100.0, 1.0e300, 1.0e22, 0.001, 9.995, 5.0e-324],
        o <- options do
      show(fn -> {x, o, :erlang.float_to_binary(x, o)} end)
    end

    # BEAM drops the zeros of the integer part when it prints 1.0e22 this way.
    for x <- [2.5, 100.0, -120.0] do
      show(fn -> :erlang.float_to_binary(x, [{:decimals, 0}, :compact]) end)
    end

    for x <- [3_297_129_961_650.65625, 9007199254740991.0, 9007199254740992.0, 123456789.0, 1.0e5, 1.0e-3, 1.0e-4] do
      show(fn -> :erlang.float_to_list(x, [:short]) end)
      show(fn -> to_string(x) end)
    end

    show(fn -> :erlang.float_to_list(1.5) end)
    show(fn -> :erlang.float_to_list(id(1), [:short]) end)
    show(fn -> :erlang.float_to_binary(id(:a)) end)
  end

  defp syntax do
    texts =
      ~w(1.5 .5 1. +1.5 -1.5 1.5e3 1.5E3 1.5e 1.5e+ 1.5e+3 1.5e-3 1e3 1.0e400 -1.0e400 1.0e-400 1_0.5 -.5 +-1.5) ++
        ~w(1.5e3.0 inf nan infinity 0x1.8p1 -0.0 1.5f 00001.50000 1.5e0000000000003 1 . e) ++
        ["", " 1.5", "1.5 ", "1.5\n", "123456789012345678901234567890.123456789012345678901234567890"]

    for text <- texts do
      show(fn -> {text, :erlang.binary_to_float(text)} end)
      show(fn -> {text, :erlang.list_to_float(String.to_charlist(text))} end)
    end

    show(fn -> :erlang.list_to_float([?1, ?., id(?5 + 256)]) end)
    show(fn -> :erlang.list_to_float([?1, ?., ?5 | id(:x)]) end)
    show(fn -> :erlang.list_to_float([?1, ?., ?5, id(-1)]) end)
    show(fn -> :erlang.list_to_float(id("1.5")) end)
    show(fn -> :erlang.binary_to_float(id(~c"1.5")) end)
  end

  # Floats from a fixed sequence of bit patterns, of which half have a small
  # exponent.
  defp random(0, _), do: :ok

  defp random(n, seed) do
    seed = rem(seed * 6_364_136_223_846_793_005 + 1_442_695_040_888_963_407, 18_446_744_073_709_551_616)

    bits =
      if rem(n, 2) == 0,
        do: seed,
        else: Bitwise.bor(Bitwise.band(seed, 0x000FFFFFFFFFFFFF), Bitwise.bsl(1005 + rem(n, 60), 52))

    show(fn ->
      x = :erlang.binary_to_term(<<131, 70, bits::64>>)

      for o <- [[:short], [scientific: 5], [decimals: 1], [decimals: 3], [decimals: 7], []] do
        try do
          :erlang.float_to_binary(x, o)
        rescue
          ArgumentError -> :badarg
        end
      end
    end)

    show(fn -> :erlang.float(seed * seed) end)
    show(fn -> seed / 3 end)
    random(n - 1, seed)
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
