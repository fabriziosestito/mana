defmodule Conf.Unicode do
  @moduledoc """
  unicode:characters_to_binary and characters_to_list with every encoding, and
  what they return for invalid and incomplete input.
  """

  @data [
    {<<97, 255, 98>>, :utf8},
    {[<<97, 255>>, ~c"b"], :utf8},
    {[97, 0xD800, 98], :utf8},
    {[97 | <<255>>], :utf8},
    {[[97, <<255, 1>>], 98], :utf8},
    {<<97, 195>>, :utf8},
    {[<<195>>, <<169>>], :utf8},
    {[<<195>>, 98], :utf8},
    {[<<97, 195>>, []], :utf8},
    {[[<<97, 195>>], <<169, 98>>, 99], :utf8},
    {[<<97, 226>>, <<130>>, <<172>>], :utf8},
    {[<<97, 226>>, <<130>>], :utf8},
    {[<<97, 226>>, <<130>>, 5], :utf8},
    {[<<97, 226, 130>>, <<255>>, 5], :utf8},
    {[97, 0x110000], :utf8},
    {[97, -1], :utf8},
    {[97, :a], :utf8},
    {:a, :utf8},
    {[97 | 98], :utf8},
    {[97, 1.0], :utf8},
    {[97, 1_180_591_620_717_411_303_424], :utf8},
    {<<233, 97>>, :latin1},
    {[233, 256, 97], :latin1},
    {[<<233>>, 255], :latin1},
    {<<0, 97, 0, 98>>, :utf16},
    {<<0, 97, 0>>, :utf16},
    {<<216, 0, 220, 0>>, :utf16},
    {<<216, 0, 0, 97>>, :utf16},
    {<<220, 0, 0, 97>>, :utf16},
    {<<216, 0>>, :utf16},
    {<<97, 0>>, {:utf16, :little}},
    {[<<0>>, <<97>>], :utf16},
    {[<<0>>, 98], :utf16},
    {<<0, 0, 0, 97>>, :utf32},
    {<<0, 0, 0>>, :utf32},
    {<<0, 17, 0, 0>>, :utf32},
    {<<0, 0, 216, 0>>, :utf32},
    {<<97, 0, 0, 0, 1>>, {:utf32, :little}},
    {[0x20AC, <<195, 169>>], :unicode},
    {"x", :bogus},
    {"x", {:utf16, :middle}},
    {<<237, 160, 128>>, :utf8},
    {<<244, 144, 128, 128>>, :utf8},
    {<<192, 128>>, :utf8},
    {<<240, 128>>, :utf8},
    {[], :utf8},
    {"", :utf16},
    {[[[]], "a"], :utf8},
    {[256, <<255>>], :latin1}
  ]

  def go do
    for {data, encoding} <- @data do
      show({:binary, data, encoding, try_it(fn -> to_binary(data, encoding) end)})
      show({:list, data, encoding, try_it(fn -> :unicode.characters_to_list(data, encoding) end)})
    end

    for data <- [<<97, 195, 169, 226, 130, 172, 240, 159, 152, 128>>, [233, 256], [8364, "x"]],
        out <- [:latin1, :utf8, :utf16, :utf32, {:utf16, :little}, {:utf32, :little}, :bogus] do
      show({out, try_it(fn -> :unicode.characters_to_binary(data, :utf8, out) end)})
    end

    show(:unicode.characters_to_binary(<<233>>, :latin1, :latin1))
    show(try_it(fn -> List.to_string([97, 0xD800]) end))
    show(try_it(fn -> String.to_charlist(<<97, 255>>) end))
    # Long enough to collect while the tuple is built.
    long = [String.duplicate("aé", 5000), 0xD800, [1, [2 | <<3>>]]]
    {:error, good, rest} = :unicode.characters_to_list(long)
    show({length(good), rest})
    {:error, good, rest} = to_binary([[long], <<255>>], :utf8)
    show({byte_size(good), rest})
    :ok
  end

  defp to_binary(data, encoding), do: :unicode.characters_to_binary(data, encoding)

  defp show(term), do: IO.inspect(term, charlists: :as_lists, binaries: :as_binaries, limit: 40)

  defp try_it(fun) do
    fun.()
  rescue
    e -> e.__struct__
  end
end
