defmodule Conf.Big do
  @moduledoc """
  Bignums against the BEAM oracle. The program checks overflow promotion
  and demotion at every ±2^60 boundary, decimal printing, and exact
  comparisons (also against floats and as map keys). It also checks bit ops
  and shifts across the boundary, and a factorial loop that stresses
  shared-old-space allocation.
  """

  @small_max 1_152_921_504_606_846_975
  @small_min -1_152_921_504_606_846_976

  def go do
    # Promotion at the boundaries. Every arm must round-trip through BEAM.
    :erlang.display(@small_max + 1)
    :erlang.display(@small_min - 1)
    :erlang.display(-@small_min)
    :erlang.display(abs(@small_min))
    :erlang.display(div(@small_min, -1))
    :erlang.display(@small_max * 2)
    :erlang.display(@small_min * 2)
    :erlang.display(1_073_741_824 * 1_073_741_824)

    # Demotion: big - big is small again.
    big = @small_max + 10
    :erlang.display(big - 20)
    :erlang.display(big - big)
    :erlang.display(is_integer(big) and is_number(big))

    # Big literals and arithmetic on them.
    huge = 123_456_789_012_345_678_901_234_567_890
    :erlang.display(huge)
    :erlang.display(huge + 1)
    :erlang.display(huge * huge)
    :erlang.display(div(huge, 1_000_000_000))
    :erlang.display(rem(huge, 97))
    :erlang.display(-huge)
    :erlang.display(huge - huge)

    # div/rem sign matrix. div truncates, and rem takes the dividend sign.
    :erlang.display({div(-huge, 7), rem(-huge, 7)})
    :erlang.display({div(huge, -7), rem(huge, -7)})

    # Comparison matrix: exact int/int, int/float, ordering, and map keys.
    :erlang.display(huge > @small_max)
    :erlang.display(-huge < @small_min)
    :erlang.display(huge == huge + 0)
    :erlang.display(huge === huge)
    :erlang.display(9_007_199_254_740_993 == 9_007_199_254_740_992)
    :erlang.display(min(huge, 5))
    m = %{huge => :big, (huge + 1) => :bigger, 5 => :small}
    :erlang.display(map_size(m))
    :erlang.display(Map.get(m, huge))
    :erlang.display(Enum.sort(Map.keys(m)))

    # shifts and bit ops across the boundary
    :erlang.display(Bitwise.bsl(1, 100))
    :erlang.display(Bitwise.bsr(Bitwise.bsl(1, 100), 100))
    :erlang.display(Bitwise.bsl(-1, 65))
    :erlang.display(Bitwise.bsr(-1024, 3))
    :erlang.display(Bitwise.bsr(Bitwise.bsl(-3, 80), 79))
    :erlang.display(Bitwise.band(Bitwise.bsl(1, 100) + 255, 255))
    :erlang.display(Bitwise.bor(Bitwise.bsl(1, 70), 1))
    :erlang.display(Bitwise.bxor(Bitwise.bsl(1, 70), Bitwise.bsl(1, 70)))
    :erlang.display(Bitwise.bnot(Bitwise.bsl(1, 90)))

    two64 = Bitwise.bsl(1, 64)
    values = [0, 1, -1, 7, -8, @small_max, @small_min, @small_max + 1, @small_min - 1]
    values = values ++ for(v <- [two64 - 1, two64, two64 + 1, huge, huge * huge], w <- [v, -v], do: w)

    for a <- values, b <- values do
      :erlang.display({a, b, Bitwise.band(a, b), Bitwise.bor(a, b), Bitwise.bxor(a, b)})
    end

    # to_string/inspect path
    :erlang.display(Integer.to_string(huge) == "123456789012345678901234567890")

    # Factorial: promotion, big×small multiplication, and old-space churn.
    :erlang.display(fact(50))
    :erlang.display(rem(fact(200), 1_000_000_007))
    :erlang.display(byte_size(Integer.to_string(fact(200))))

    # float boundary
    :erlang.display(1.0e18 < huge)
    :erlang.display(huge * 1.0 > 1.0e29)

    # ETF round-trips at and past one limb
    for v <- [two64, -two64, huge, -huge, Bitwise.bsl(1, 200), @small_max + 1] do
      :erlang.display(:erlang.binary_to_term(:erlang.term_to_binary(v)) == v)
    end

    :erlang.display(:binary.decode_unsigned(<<255, 255, 255, 255, 255, 255, 255, 255, 255>>))
    :erlang.display(:binary.decode_unsigned(:binary.copy(<<170>>, 16), :little))

    # Float to integer beyond the small range.
    :erlang.display(trunc(1.0e30))
    :erlang.display(round(-1.0e25))
    :erlang.display(:erlang.float(huge) == 1.2345678901234568e29)

    # Time: true Unix epoch. The values are nondeterministic, so only facts print.
    secs = :os.system_time(:second)
    ns = :os.system_time(:nanosecond)
    :erlang.display(secs > 1_700_000_000 and secs < 2_000_000_000)
    :erlang.display(ns > Bitwise.bsl(1, 60))
    back = :erlang.convert_time_unit(ns, :nanosecond, :second)
    :erlang.display(abs(back - secs) <= 2)

    segments(huge)

    :erlang.display(:done)
    :ok
  end

  # Integer segments whose values or sizes exceed a small integer.
  defp segments(huge) do
    vals = [0, 1, -1, 0xF0 * Bitwise.bsl(1, 56), @small_max + 1, @small_min - 1, huge, -huge]
    vals = vals ++ [Bitwise.bsl(1, 100), -Bitwise.bsl(1, 100), -Bitwise.bsl(1, 64)]

    for v <- vals, v = opaque(v) do
      :erlang.display({<<v::64>>, <<v::little-64>>, <<v::56>>, <<v::72>>, <<v::little-72>>})
      :erlang.display({<<v::128>>, <<v::little-128>>, <<v::256>>, <<v::signed-little-200>>})
      size = opaque(96)
      :erlang.display({<<v::size(size)>>, <<v::little-size(size)>>})
      read(<<v::128, "ab">>)
    end

    for top <- [0x0F, 0x10, 0x7F, 0x80, 0xEF, 0xF0, 0xFF], low <- [0, 1] do
      read(opaque(<<top, low::56, "ab">>))
      read(opaque(<<low, 0::48, top, "ab">>))
    end

    <<x::64, r::binary>> = opaque(<<0xF0, 1::56, "ab">>)
    :erlang.display({x, r, x == 0xF000000000000001, x + 1, x - Bitwise.bsl(1, 63)})
    :erlang.display(literal(opaque(<<0xF000000000000001::64>>)))
    :erlang.display(literal(opaque(<<Bitwise.bsl(1, 100)::128>>)))
    :erlang.display(<<-0x10000000000000000000000001::128, -0x8000000000000001::little-72>>)
    :erlang.display(catch_error(fn -> <<opaque(:atom)::128>> end))
  end

  defp read(bin) do
    <<a::64, _::binary>> = bin
    <<b::signed-64, _::binary>> = bin
    <<c::little-64, _::binary>> = bin
    <<d::little-signed-64, _::binary>> = bin
    :erlang.display({a, b, c, d})
    wide = byte_size(bin) - 1
    <<e::size(^wide)-unit(8), _::binary>> = bin
    <<f::signed-size(^wide)-unit(8), _::binary>> = bin
    <<g::little-size(^wide)-unit(8), _::binary>> = bin
    <<h::little-signed-size(^wide)-unit(8), _::binary>> = bin
    :erlang.display({e, f, g, h})
    <<i::72, _::binary>> = bin
    <<j::little-signed-72, _::binary>> = bin
    :erlang.display({i, j})
  end

  defp literal(<<0xF000000000000001::64>>), do: :high
  defp literal(<<0x10000000000000000000000000::128>>), do: :wide

  defp opaque(x), do: Process.get(:none, x)

  defp catch_error(f) do
    f.()
  rescue
    e -> e.__struct__
  end

  defp fact(0), do: 1
  defp fact(n), do: n * fact(n - 1)
end
