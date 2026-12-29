defmodule Conf.Literals do
  import Bitwise

  # Long constants. Each one is a literal in the Core Erlang of the module.
  @words for n <- 1..4000, do: "word #{n}"
  @numbers Enum.to_list(1..10_000)
  @table for n <- 1..300, do: {n, [name: "row #{n}", tags: [:a, :b], ratio: n / 7]}
  @improper Enum.reduce(1..2000, :end, &[&1 | &2])
  @wide List.to_tuple(Enum.to_list(1..500))
  @bits <<5::3, 1, 2, 3::size(5)>>

  def go do
    :erlang.display({length(@words), hd(@words), List.last(@words)})
    :erlang.display(IO.iodata_to_binary(@words) |> byte_size())
    :erlang.display({length(@numbers), Enum.sum(@numbers)})
    :erlang.display(Enum.at(@table, 250))
    :erlang.display({hd(@improper), last(@improper)})
    :erlang.display({tuple_size(@wide), elem(@wide, 499), bit_size(@bits)})
    :erlang.display({known?("word 3999"), known?("word 4001")})
    :erlang.display(literals({"a 'quoted' atom", :"it's \\ é λ", -0.0, 1.0e300, 1 <<< 80}))
  end

  defp known?(word) when word in @words, do: true
  defp known?(_word), do: false

  defp last([_ | tail]), do: last(tail)
  defp last(tail), do: tail

  defp literals(term), do: %{term => [~c"text", [] | :tail]}
end
