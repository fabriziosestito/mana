defmodule Conf.BitSegment do
  @moduledoc """
  Conformance program for segments that are not a whole number of bytes, or that
  do not start at the start of a byte.
  """

  import Bitwise

  @values [0, 1, -1, 5, -6, 0xABC, 0x1234567, -0x1234567, (1 <<< 57) + 3, (1 <<< 60) - 1] ++
            [-(1 <<< 60), (1 <<< 63) + 0x55, 0xFEDCBA9876543210, -0xFEDCBA9876543210] ++
            [(1 <<< 130) + 0xA5A5A5A5A5A5A5, -(1 <<< 129) + 77]
  @widths [0, 1, 3, 7, 8, 9, 12, 16, 31, 56, 57, 58, 60, 61, 62, 63, 64, 65, 72, 100, 131]
  @source for i <- 0..19, into: <<>>, do: <<rem(i * 151 + 0x9D, 256)>>

  def go do
    uuid()
    nibbles()
    static()
    for offset <- 0..9, width <- @widths, do: show(dynamic(offset, width))
    bad_values()
    sizes()
    rests()
    literals()
    others()
    libraries()
    loop()
  end

  defp uuid do
    <<u0::48, _::4, u1::12, _::2, u2::62>> = binary_part(@source, 0, 16)
    id = <<u0::48, 4::4, u1::12, 2::2, u2::62>>
    IO.inspect({u0, u1, u2, id})
    text = encode(id)
    IO.inspect({text, decode(text) == id})
    <<sign::1, exponent::11, fraction::52>> = <<-1234.5678::float>>
    IO.inspect({sign, exponent, fraction, <<0::1, exponent::11, fraction::52>>})
  end

  defp encode(
         <<a1::4, a2::4, a3::4, a4::4, a5::4, a6::4, a7::4, a8::4, b1::4, b2::4, b3::4, b4::4,
           c1::4, c2::4, c3::4, c4::4, d1::4, d2::4, d3::4, d4::4, e1::4, e2::4, e3::4, e4::4,
           e5::4, e6::4, e7::4, e8::4, e9::4, e10::4, e11::4, e12::4>>
       ) do
    <<e(a1), e(a2), e(a3), e(a4), e(a5), e(a6), e(a7), e(a8), ?-, e(b1), e(b2), e(b3), e(b4), ?-,
      e(c1), e(c2), e(c3), e(c4), ?-, e(d1), e(d2), e(d3), e(d4), ?-, e(e1), e(e2), e(e3), e(e4),
      e(e5), e(e6), e(e7), e(e8), e(e9), e(e10), e(e11), e(e12)>>
  end

  defp decode(
         <<a1, a2, a3, a4, a5, a6, a7, a8, ?-, b1, b2, b3, b4, ?-, c1, c2, c3, c4, ?-, d1, d2, d3,
           d4, ?-, e1, e2, e3, e4, e5, e6, e7, e8, e9, e10, e11, e12>>
       ) do
    <<d(a1)::4, d(a2)::4, d(a3)::4, d(a4)::4, d(a5)::4, d(a6)::4, d(a7)::4, d(a8)::4, d(b1)::4,
      d(b2)::4, d(b3)::4, d(b4)::4, d(c1)::4, d(c2)::4, d(c3)::4, d(c4)::4, d(d1)::4, d(d2)::4,
      d(d3)::4, d(d4)::4, d(e1)::4, d(e2)::4, d(e3)::4, d(e4)::4, d(e5)::4, d(e6)::4, d(e7)::4,
      d(e8)::4, d(e9)::4, d(e10)::4, d(e11)::4, d(e12)::4>>
  end

  defp e(n) when n < 10, do: ?0 + n
  defp e(n), do: ?a + n - 10
  defp d(c) when c in ?0..?9, do: c - ?0
  defp d(c) when c in ?a..?f, do: c - ?a + 10

  defp nibbles do
    IO.inspect(for <<a::4, b::4 <- @source>>, do: a * 16 - b)
    IO.inspect(for <<a::3, b::5, c::1, d::7 <- @source>>, do: {a, b, c, d})
    IO.inspect(for x <- 0..40, into: <<>>, do: <<x::3, x::little-5, x::2, x::6>>)
  end

  # Every segment has a constant offset and a constant size.
  for offset <- [1, 4, 7], width <- [2, 8, 13, 16, 57, 58, 61, 64, 70] do
    pad = rem(16 - rem(offset + width, 8), 8)

    defp build(unquote(offset), unquote(width), v) do
      {<<0x55::unquote(offset), v::unquote(width), 0x2A::unquote(pad)>>,
       <<0x55::unquote(offset), v::little-unquote(width), 0x2A::unquote(pad)>>}
    end

    defp match(unquote(offset), unquote(width), bin) do
      <<a::unquote(offset), big::unquote(width), _::unquote(pad), _::binary>> = bin
      <<_::unquote(offset), little::little-unquote(width), b::unquote(pad), _::binary>> = bin
      <<_::unquote(offset), big_signed::signed-unquote(width), _::unquote(pad), _::binary>> = bin

      <<_::unquote(offset), little_signed::little-signed-unquote(width), _::unquote(pad),
        rest::binary>> = bin

      {a, b, big, little, big_signed, little_signed, rest}
    end
  end

  defp static do
    for offset <- [1, 4, 7], width <- [2, 8, 13, 16, 57, 58, 61, 64, 70] do
      IO.inspect({offset, width, match(offset, width, @source)})
      show(for v <- @values, do: build(offset, width, v))
    end
  end

  defp dynamic(offset, width) do
    pad = rem(16 - rem(offset + width, 8), 8)
    <<_::size(^offset), big::size(^width), _::size(^pad), rest::binary>> = @source
    <<_::size(^offset), little::little-size(^width), _::size(^pad), ^rest::binary>> = @source
    <<_::size(^offset), signed::signed-size(^width), _::size(^pad), ^rest::binary>> = @source

    <<_::size(^offset), little_signed::little-signed-size(^width), _::size(^pad), ^rest::binary>> =
      @source

    built =
      for v <- @values do
        {<<0x155::size(offset), v::size(width), 0x2A::size(pad)>>,
         <<0x155::size(offset), v::little-size(width), 0x2A::size(pad)>>}
      end

    {offset, width, big, little, signed, little_signed, rest, built}
  end

  defp bad_values do
    for v <- [:a, 1.0, "a", nil, 1 <<< 80] do
      IO.inspect({v, attempt(fn -> <<v::4, 1::4>> end), attempt(fn -> <<1::4, v::4>> end)})
      IO.inspect({v, attempt(fn -> <<v::4, 1::60>> end), attempt(fn -> <<1::60, v::4>> end)})
      IO.inspect({v, attempt(fn -> <<1::size(four()), v::size(four())>> end)})
    end
  end

  defp four, do: String.length("four")

  defp sizes do
    for size <- [0, 4, 8, 12, 20, 24, 28, 36, -4, :a, 1.0, 1 <<< 70, -(1 <<< 70)] do
      IO.inspect({size, sized(<<0xA1, 0xB2, 0xC3>>, size), exact(<<0xA1, 0xB2, 0xC3>>, size)})
    end

    for size <- [-4, :a, 1.0, -(1 <<< 70)] do
      IO.inspect({size, attempt(fn -> <<1::4, 1::size(size)>> end)})
    end

    for size <- 0..5, do: IO.inspect({size, attempt(fn -> <<3::8, 1::size(size)-unit(16)>> end)})
    <<n::4, x::size(n), y::little-size(n)-unit(3), rest::binary>> = <<0x7F, 0x1E, 2, 3, 9>>
    IO.inspect({n, x, y, rest})
  end

  defp sized(bin, s) do
    case bin do
      <<a::size(^s), b::4, rest::binary>> -> {a, b, rest}
      <<a::size(^s), rest::binary>> -> {a, rest}
      _ -> :none
    end
  end

  defp exact(bin, s) do
    case bin do
      <<a::size(^s)>> -> {:one, a}
      <<a::size(^s), b::size(^s)>> -> {:two, a, b}
      <<a::4, b::size(^s)>> -> {:nibble, a, b}
      <<a::little-size(^s), b::size(^s), c::size(^s)>> -> {:three, a, b, c}
      _ -> :none
    end
  end

  defp rests do
    for bin <- [<<>>, <<1>>, <<1, 2>>, <<1, 2, 3>>, <<0x51, 2, 3, 4>>] do
      IO.inspect({bin, rest(bin), whole(bin), total(bin), bits(bin, 16), bits(bin, 8)})
    end
  end

  defp rest(<<x::4, rest::binary>>), do: {4, x, rest}
  defp rest(<<x::12, y::4, rest::binary>>), do: {16, x, y, rest}
  defp rest(_), do: :none

  defp whole(<<5::4, x::4, rest::binary>>), do: {5, x, rest}
  defp whole(<<x::3, y::5, rest::binary-size(2)>>), do: {x, y, rest}
  defp whole(<<x::3, y::5, rest::binary-unit(16)>>), do: {:unit, x, y, rest}
  defp whole(_), do: :none

  defp total(<<x::9>>), do: {9, x}
  defp total(<<x::9, y::7>>), do: {x, y}
  defp total(<<x::9, y::15>>), do: {:three, x, y}
  defp total(_), do: :none

  defp bits(bin, n) do
    case bin do
      <<x::size(^n), rest::bitstring>> -> {x, rest}
      _ -> :none
    end
  end

  defp literals do
    for bin <- [<<0x5A, 0xBC>>, <<0xFF, 0xFF>>, <<0x1F, 0xF0>>, <<0x2A, 0x0B>>, <<0, 0>>] do
      IO.inspect({bin, literal(bin), literal_wide(<<bin::binary, 0::56, 7::4, 1::4>>)})
    end

    IO.inspect({<<5::4, 0xABC::12>>, <<5::4, 0xABC::little-12>>, <<-1::3, 0::5>>})
    IO.inspect({<<1::1, 0x123456789ABCDEF0123456789::103>>, <<1::4, "ab", 2::4>>})
    x = String.length("four")
    IO.inspect({<<x::4, 0x123456789ABCDEF0123456789::16, 7::4>>, <<x::4, -2::8, x::little-3, 1::1>>})
    IO.inspect({<<1::4, -0x123456789ABCDEF0123456789::little-100>>, <<300::4, 4::4>>})
  end

  defp literal(<<5::4, x::12>>), do: {:five, x}
  defp literal(<<_::4, -1::signed-4, x::4, -1::signed-4>>), do: {:minus_one, x}
  defp literal(<<1::4, 0xFF::8, x::4>>), do: {:byte, x}
  defp literal(<<x::4, 0xBA0::little-12>>), do: {:little, x}
  defp literal(_), do: :none

  defp literal_wide(<<_::4, 0xFF000000000000007::68, x::4, _::4>>), do: {:wide, x}
  defp literal_wide(<<_::9, 0::63, x::8>>), do: {:zeros, x}
  defp literal_wide(_), do: :none

  # A binary, a float and a code point can start inside a byte.
  defp others do
    part = @source |> binary_part(1, 11) |> :binary.copy(9)

    for {build, match} <- [
          {fn -> <<9::4, part::binary, 6::4>> end,
           fn <<a::4, x::binary-size(99), b::4>> -> {a, x, b} end},
          {fn -> <<9::5, part::binary-size(3), 6::3>> end,
           fn <<a::5, x::binary-size(3), b::3>> -> {a, x, b} end},
          {fn -> <<1::1, 1.5::float, 1::little-7>> end, fn <<a::1, x::float, b::7>> -> {a, x, b} end},
          {fn -> <<1::1, -2.5::float-little-32, 1::7>> end,
           fn <<a::1, x::float-little-32, b::7>> -> {a, x, b} end},
          {fn -> <<1::6, 0.5::float-16, 1::2>> end, fn <<a::6, x::float-16, b::2>> -> {a, x, b} end},
          {fn -> <<9::4, "aé€𐍈"::utf8, 6::4>> end,
           fn <<a::4, x::utf8, y::utf8, z::utf8, w::utf8, b::4>> -> {a, x, y, z, w, b} end},
          {fn -> <<9::3, 0x10348::utf16, ?a::utf16-little, 6::5>> end,
           fn <<a::3, x::utf16, y::utf16-little, b::5>> -> {a, x, y, b} end},
          {fn -> <<9::3, 0x10348::utf32, ?a::utf32-little, 6::5>> end,
           fn <<a::3, x::utf32, y::utf32-little, b::5>> -> {a, x, y, b} end}
        ] do
      bin = build.()
      IO.inspect({bin, match.(bin), attempt(fn -> match.(<<0xFF, bin::binary>>) end)})
    end

    utf = <<0x06, 0x10, 0x06, 0x20, 0x0F, 0xF0>>
    sized = <<0x12, 0x30, 0x24, 0x56, 0x78>>
    IO.inspect(for <<_::4, x::utf8, _::4 <- utf>>, do: x)
    IO.inspect(for <<n::4, x::binary-size(n), _::4 <- sized>>, do: x)
  end

  defp libraries do
    hex = :binary.encode_hex(@source)
    IO.inspect({hex, :binary.decode_hex(hex) == @source, attempt(fn -> :binary.decode_hex("0") end)})

    for n <- 0..20 do
      hex = @source |> binary_part(0, n) |> :binary.encode_hex(:lowercase)
      IO.inspect({n, :binary.decode_hex(hex), attempt(fn -> :binary.decode_hex(hex <> "0g") end)})
    end

    IO.inspect({Base.encode16(@source), Base.decode16("0AfF", case: :mixed)})

    for x <- ["0", "1.5", "-0.1", "123456789.987654321", "1e300", "-1e-300"] do
      IO.inspect({x, x |> Decimal.new() |> Decimal.to_float()})
    end

    {:ok, raw} = Ecto.UUID.dump("0f1e2d3c-4b5a-4978-8695-a4b3c2d1e0ff")
    IO.inspect({raw, Ecto.UUID.load(raw), Ecto.UUID.cast(raw), Ecto.UUID.dump("0f1e")})
    <<_::64, ?-, _::32, ?-, version, _::24, ?-, variant, _::binary>> = Ecto.UUID.generate()
    IO.inspect({version, variant in ~c"89ab"})

    for n <- 0..6 do
      part = binary_part(@source, 0, n)
      IO.inspect({n, Base.encode32(part), Base.encode64(part), Base.url_encode64(part)})
      IO.inspect(part |> Base.encode32() |> Base.decode32!() == part)
      IO.inspect(part |> Base.hex_encode32() |> Base.hex_decode32!() == part)
      IO.inspect(part |> Base.encode64() |> Base.decode64!() == part)
    end
  end

  defp loop do
    ids =
      for i <- 1..3_000 do
        <<u0::48, _::4, u1::12, _::2, u2::62>> = <<i * 0x9E3779B97F4A7C15 * 0xD1B54A32D192ED03::128>>
        <<u0::48, 4::4, u1::12, 2::2, u2::62>>
      end

    IO.inspect({:erlang.phash2(ids), Enum.all?(ids, &(decode(encode(&1)) == &1))})
  end

  # Without the limit of `inspect`, which would hide most of the bytes.
  defp show(term), do: IO.puts(inspect(term, limit: :infinity, width: :infinity))

  defp attempt(fun) do
    fun.()
  catch
    class, reason when class == :error and is_tuple(reason) -> {class, elem(reason, 0)}
    class, reason -> {class, reason}
  end
end
