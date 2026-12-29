defmodule Conf.Clauses do
  @moduledoc """
  Functions with many clauses that start with a literal: clauses with the same
  literal, guards that fail, more arguments, and no clause that matches.
  """

  import Bitwise

  for n <- 1..3000 do
    def table(unquote(n * 7)), do: {unquote(rem(n, 13)), unquote("entry #{n}")}
  end

  def table(n) when n < 0, do: :negative
  def table(_), do: :none

  def go do
    IO.inspect(for n <- [7, 14, 15, 21_000, 21_007, 0, -7, :atom, 7.0, 1 <<< 70], do: table(n))

    for a <- [0, 1, 2, 3, 4, 5, [], nil, 1.0], b <- [0, 1, :x] do
      IO.inspect({a, b, attempt(fn -> guarded(a, b) end), attempt(fn -> strict(a, b) end)})
    end

    for text <- ["", "a", "ab", "abc", "ac", "acd", "b", "bc", "c", "\0", :a, "xyz"] do
      IO.inspect({text, prefix(text), attempt(fn -> tail(text) end)})
    end
  end

  defp guarded(1, b) when b > 5, do: {:one_big, b}
  defp guarded(2, 0), do: :two_zero
  defp guarded(1, 0), do: :one_zero
  defp guarded(3, b) when is_atom(b), do: {:three, b}
  defp guarded([], b), do: {:empty, b}
  defp guarded(1, 1), do: :one_one
  defp guarded(2, b) when is_integer(b), do: {:two, b}
  defp guarded(a, 0) when is_integer(a), do: {:zero, a}
  defp guarded(1, b), do: {:late_one, b}
  defp guarded(a, b), do: {:other, a, b}

  defp strict(0, 0), do: :a
  defp strict(1, 0), do: :b
  defp strict(0, 1), do: :c
  defp strict(2, :x), do: :d
  defp strict(0, b) when b == :x, do: :e

  defp prefix("ab" <> rest), do: {:ab, rest}
  defp prefix("b"), do: :b
  defp prefix("ac"), do: :ac
  defp prefix("a" <> rest) when byte_size(rest) > 1, do: {:a_long, rest}
  defp prefix("bc" <> _), do: :bc
  defp prefix("a" <> _), do: :a
  defp prefix(<<0>>), do: :zero
  defp prefix(other), do: {:other, other}

  defp tail("ab" <> _), do: 1
  defp tail("ac"), do: 2
  defp tail("b"), do: 3
  defp tail("a"), do: 4

  defp attempt(f) do
    f.()
  rescue
    e -> e.__struct__
  end
end
