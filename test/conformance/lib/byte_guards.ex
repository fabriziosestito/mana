defmodule Conf.ByteGuards do
  @moduledoc """
  Clauses that compare a byte of a binary with a constant in the guard, as the
  encoders of `Jason` do.
  """

  def go do
    text = "ab\"\\é\n" <> <<0, 255>> <> "zz"
    IO.inspect(escape(text, []))
    IO.inspect(for byte <- 0..255, do: class(<<byte, "rest">>))
    IO.inspect(for binary <- ["", "a", "ab", "b", <<200>>], do: signed(binary))
    IO.inspect(for binary <- ["", "a", "ab", "xb", "xbc", "bb"], do: second(binary))
    IO.inspect(for binary <- [<<1, 7>>, <<2, 7, 8>>, <<2, 7>>, <<3>>], do: sized(binary))
    IO.inspect(Jason.encode!(%{text: "tab\t \"é\" " <> String.duplicate("xyz", 40)}))
    long = String.duplicate("The quick brown fox\n", 20_000)
    IO.inspect(byte_size(Jason.encode!(long)))
    IO.inspect(Jason.decode!(Jason.encode!(long)) == long)
  end

  for {byte, text} <- [{?", "\\\""}, {?\\, "\\\\"}, {?\n, "\\n"}, {0, "\\0"}] do
    defp escape(<<byte, rest::bits>>, acc) when byte === unquote(byte),
      do: escape(rest, [acc | unquote(text)])
  end

  defp escape(<<byte, rest::bits>>, acc) when byte == 255, do: escape(rest, [acc, {byte}])
  defp escape(<<char::utf8, rest::bits>>, acc), do: escape(rest, [acc, <<char::utf8>>])
  defp escape(<<>>, acc), do: acc

  defp class(<<byte, _::binary>>) when byte === ?a, do: {:a, byte}
  defp class(<<byte, _::binary>>) when 98 == byte, do: {:b, byte}
  defp class(<<byte, _::binary>>) when byte === 256, do: :never
  defp class(<<byte, _::binary>>) when byte in ?0..?9, do: :digit
  defp class(<<byte, rest::binary>>) when byte === 255, do: rest
  defp class(<<_, _::binary>>), do: 0

  defp signed(<<byte::signed, rest::binary>>) when byte === 200, do: {:wrong, rest}
  defp signed(<<byte::signed, rest::binary>>) when byte === ?a, do: rest
  defp signed(<<byte::signed, _::binary>>), do: byte
  defp signed(_), do: nil

  defp second(<<first, byte, rest::binary>>) when byte === ?b, do: {first, rest}
  defp second(binary), do: binary

  defp sized(<<size, value::binary-size(size)>>) when size === 2, do: {:two, value}
  defp sized(<<size, value::binary-size(size)>>), do: {size, value}
  defp sized(_), do: nil
end
