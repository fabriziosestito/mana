defmodule CollidingKeys do
  @moduledoc """
  Binaries with the same hash in a large map, on BEAM and here.

  The hash of a binary of 32 bytes mixes four words into a state of two. The
  first two words give a state, and the last two are solved for the state that
  all the keys must end in. This is the arithmetic of `make_internal_hash` in
  `erl_term_hashing.c` of ERTS. A test checks the hashes on BEAM.
  """

  import Bitwise

  @words 0x10000000000000000
  @c1 0x87C37B91114253D5
  @c2 0x4CF5AD432745937F
  @alpha 0x52DCE729
  @beta 0x38495AB5

  def keys(count), do: Enum.map(1..count, &key/1)

  def key(n) do
    {a, b} = start(n, 0)
    {end_a, end_b} = target()
    x = ror(mul(end_a - @alpha, inverse(5)) - b, 27) |> bxor(a)
    first = mul(ror(mul(x, inverse(@c2)), 31), inverse(@c1))
    y = ror(mul(end_b - @beta, inverse(5)) - end_a, 31) |> bxor(b)
    second = mul(ror(mul(y, inverse(@c1)), 33), inverse(@c2))
    <<n::little-64, 0::64, first::little-64, second::little-64>>
  end

  defp target, do: start(0, 0) |> mix(0, 0)

  defp start(x, y), do: {0, 0} |> mix(11, 256) |> mix(x, y)

  defp mix({a, b}, x, y) do
    a = bxor(a, mul(rol(mul(x, @c1), 31), @c2))
    a = word(mul(rol(a, 27) + b, 5) + @alpha)
    b = bxor(b, mul(rol(mul(y, @c2), 33), @c1))
    {a, word(mul(rol(b, 31) + a, 5) + @beta)}
  end

  defp word(x), do: Integer.mod(x, @words)
  defp mul(x, y), do: word(x * y)
  defp rol(x, n), do: x |> word() |> then(&word(&1 <<< n ||| &1 >>> (64 - n)))
  defp ror(x, n), do: rol(x, 64 - n)

  # Each step doubles the correct bits.
  defp inverse(x), do: Enum.reduce(1..6, x, fn _, y -> mul(y, 2 - x * y) end)
end
