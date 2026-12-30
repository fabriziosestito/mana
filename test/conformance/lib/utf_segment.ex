defmodule Conf.UtfSegment do
  @moduledoc """
  Conformance program for the segments utf8, utf16 and utf32 in binaries.
  """

  import Bitwise

  def go do
    code_points =
      [0, ?a, 0x7F, 0x80, 0x7FF, 0xD7FF, 0xD800, 0xDBFF, 0xDC00, 0xDFFF, 0xE000, 0xFFFE] ++
        [0xFFFF, 0x10000, 0x10FFFF, 0x110000, -1, (1 <<< 32) + 65, 1 <<< 70, :a, 1.0, "a"]

    for c <- code_points do
      IO.inspect({c, for(build <- builders(), do: attempt(fn -> build.(c) end))})
    end

    IO.inspect({<<"aé𐍈"::utf16>>, <<"aé𐍈"::utf16-little>>, <<"aé𐍈"::utf32>>})
    IO.inspect(<<?a::utf32-little, "é"::utf8, 7, ?b::utf16>>)

    binaries = [
      <<"aé𐍈"::utf8>>,
      <<"𐍈"::utf16, "z"::utf16>>,
      <<"𐍈"::utf16-little, 1>>,
      <<"𐍈"::utf32, 2>>,
      <<"é"::utf32-little, 3>>,
      <<0xD800::16>>,
      <<0xD800::16, 1::16>>,
      <<0xDC00::16, 0xD800::16>>,
      <<0x00D8::16, 0x00DC::16, 5>>,
      <<0xD800::32>>,
      <<0x110000::32>>,
      <<0xFFFFFFFF::32>>,
      <<0xC0, 0x80>>,
      <<0xED, 0xA0, 0x80>>,
      <<0xF4, 0x90, 0x80, 0x80>>,
      <<0xE2, 0x82>>,
      <<0xFFFF::16>>,
      <<0>>,
      <<>>
    ]

    for bin <- binaries do
      IO.inspect({bin, utf8(bin), utf16(bin), utf16_little(bin), utf32(bin), utf32_little(bin)})
      IO.inspect({bin, skip8(bin), skip16(bin), skip32(bin), skip_little(bin)})
      IO.inspect({bin, literal(bin), exact(bin)})
    end

    text = String.duplicate("aé𐍈", 500)
    wide = for <<c::utf8 <- text>>, into: <<>>, do: <<c::utf16-little>>
    IO.inspect({byte_size(wide), decode(wide, []) == String.to_charlist(text)})
    IO.inspect(for <<(c::utf32 <- <<"xyz"::utf32>>)>>, do: c)
  end

  defp builders do
    [
      fn c -> <<c::utf8>> end,
      fn c -> <<c::utf16>> end,
      fn c -> <<c::utf16-little>> end,
      fn c -> <<1, c::utf32, 2>> end,
      fn c -> <<c::utf32-little, c::utf16-native>> end
    ]
  end

  defp decode(<<c::utf16-little, rest::binary>>, acc), do: decode(rest, [c | acc])
  defp decode(<<>>, acc), do: Enum.reverse(acc)

  defp utf8(<<c::utf8, rest::binary>>), do: {c, rest}
  defp utf8(_), do: :none
  defp utf16(<<c::utf16, rest::binary>>), do: {c, rest}
  defp utf16(_), do: :none
  defp utf16_little(<<c::utf16-little, rest::binary>>), do: {c, rest}
  defp utf16_little(_), do: :none
  defp utf32(<<c::utf32, rest::binary>>), do: {c, rest}
  defp utf32(_), do: :none
  defp utf32_little(<<c::utf32-little, rest::binary>>), do: {c, rest}
  defp utf32_little(_), do: :none

  defp skip8(<<_::utf8, rest::binary>>), do: rest
  defp skip8(_), do: :none
  defp skip16(<<_::utf16, rest::binary>>), do: rest
  defp skip16(_), do: :none
  defp skip32(<<_::utf32, rest::binary>>), do: rest
  defp skip32(_), do: :none
  defp skip_little(<<_::utf16-little, rest::binary>>), do: {16, rest}
  defp skip_little(<<_::utf32-little, rest::binary>>), do: {32, rest}
  defp skip_little(_), do: :none

  defp literal(<<"𐍈"::utf16, _::binary>>), do: :utf16
  defp literal(<<"𐍈"::utf16-little, _::binary>>), do: :utf16_little
  defp literal(<<"𐍈"::utf32, _::binary>>), do: :utf32
  defp literal(_), do: :none

  defp exact(<<c::utf16>>), do: {16, c}
  defp exact(<<c::utf32>>), do: {32, c}
  defp exact(<<c::utf16, d::utf16>>), do: {16, c, d}
  defp exact(_), do: :none

  defp attempt(fun) do
    fun.()
  catch
    class, reason -> {class, reason}
  end
end
