defmodule Conf.Numbers do
  @moduledoc """
  Numbers at the start of a text, floats as a ratio, and :math.
  """

  def go do
    integers()
    floats()
    ratio()
    math()
  end

  defp integers do
    for s <- texts() ++ ["99999999999999999999999z", ~c"-99999999999999999999999z", " 1", "0012", "- 1"] do
      show({s, catching(fn -> :string.to_integer(id(s)) end)})
    end

    for {list, base} <- [
          {~c"ff", 16},
          {~c"+FFg", 16},
          {~c"zz", 36},
          {~c"-101", 2},
          {~c"12", 2},
          {~c"", 10},
          {~c"-", 10},
          {[?1 | ?2], 10},
          {[?1, :a], 10},
          {~c"1", 1},
          {~c"1", 37},
          {:a, 10}
        ] do
      show({list, base, catching(fn -> :erlang.list_to_integer(id(list), id(base)) end)})
      show(:erts_internal.list_to_integer(id(list), id(base)))
    end

    for {digit, n, base} <- [{?f, 40, 16}, {?9, 400, 10}] do
      show(:erlang.list_to_integer(List.duplicate(digit, n), base))
      show(:string.to_integer(List.duplicate(digit, n) ++ ~c" rest"))
    end
  end

  defp texts do
    ["12x", ~c"12 a", "-5", "+7", ~c"-9rest", "", ~c"", "x", ~c"x", "-", "1.5", "é", "12é"] ++
      [["1", ~c"2", ?3], <<255>>, :a, [:a], ["1", "x"], ["", "1"], [[], ~c"7"], ["1", :a], [?1 | "2"]]
  end

  defp floats do
    for s <-
          texts() ++
            ["-1.5e-3", "+2.0", ".5", "1.", "1.0e", "1.5e+", "1.5e1.5", "1.5.6", "1,5", ~c"1,5 z"] ++
            ["1.0e400", "1.0e309x", "1.0e-999", ["1", ".5"], "1.5é", ~c"-0.0", "1e5", "1.5E+3"] ++
            ["123456789012345678901234567890.5", "++1.0", "0.1e-5", [?1, ?., ?5, :a], [?1, ?., ?5 | :a]] do
      show({s, catching(fn -> :string.to_float(id(s)) end)})
    end
  end

  defp ratio do
    for f <- [0.75, -3.5, 0.0, 1.0e300, 5.0e-324, 2.0e-310, 3.0, 0.1, -1.0e22, 1.7976931348623157e308] do
      show({f, Float.ratio(id(f))})
    end

    show(catching(fn -> Float.ratio(id(1)) end))
  end

  defp math do
    m = id(:math)

    for f <- [:sinh, :cosh, :tanh, :asinh, :acosh, :atanh, :erf, :erfc] ++
              [:sin, :cos, :tan, :asin, :acos, :atan, :sqrt, :exp, :log, :log2, :log10, :floor, :ceil],
        x <- [0.5, 1, -0.5, 2.25, 2 ** 70, 10 ** 400, :a] do
      show({f, x, catching(fn -> apply(m, f, [x]) end)})
    end

    show({:math.sinh(0.5), :math.tanh(1), :math.erf(0.25), :math.pi(), :math.tau()})
    show({m.pow(2, 0.5), m.atan2(1, 2), m.fmod(7, 3), catching(fn -> m.fmod(1, 0) end)})
    show(Enum.map([1, 2], &:math.cosh/1))
    show(catching(fn -> :math.acosh(id(0.5)) end))
  end

  defp catching(f) do
    f.()
  catch
    class, reason -> {class, reason}
  end

  # Keeps the value unknown to the compiler.
  defp id(x), do: :erlang.binary_to_term(:erlang.term_to_binary(x))
  defp show(x), do: IO.inspect(x, charlists: :as_lists, limit: :infinity)
end
