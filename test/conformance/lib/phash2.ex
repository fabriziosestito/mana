defmodule Conf.Phash2 do
  @moduledoc "phash2/1,2 gives the values of BEAM."

  def go do
    for t <- numbers() ++ others() ++ maps() ++ deep(),
        do: IO.inspect({:erlang.phash2(t), :erlang.phash2(t, 2 ** 32), :erlang.phash2(t, 10)})

    for range <- [0, -1, 2 ** 32 + 1, 1.0, :a] do
      IO.inspect(
        try do
          :erlang.phash2(1, range)
        rescue
          e -> e.__struct__
        end
      )
    end
  end

  defp numbers do
    [0, 1, -1, 255, 256, 2 ** 27, 2 ** 27 - 1, -(2 ** 27), -(2 ** 27) - 1, 2 ** 31, 2 ** 32] ++
      [
        2 ** 40,
        -(2 ** 40),
        2 ** 59,
        2 ** 60,
        -(2 ** 60),
        2 ** 63,
        2 ** 64,
        -(2 ** 64),
        2 ** 128,
        3 ** 90
      ] ++
      [0.0, -0.0, 1.5, -1.5, 1.0e300]
  end

  defp others do
    # The reference is one that BEAM wrote.
    ref =
      <<90, 3::16, 119, 13, "nonode@nohost", 0::32, 0x299FE::32, 0x1D720002::32, 0x3B1B1935::32>>

    ref = :erlang.binary_to_term(<<131>> <> ref)

    [
      ref,
      {ref, 1},
      :a,
      nil,
      true,
      :é,
      :"",
      [],
      [[]],
      [:a],
      [[] | :a],
      [[], []],
      {},
      {:a},
      {[]},
      {[], []},
      {:a, [], :b}
    ] ++
      [
        "",
        "a",
        "abc",
        "abcdefghijk",
        "abcdefghijkl",
        "abcdefghijklm",
        String.duplicate("héé", 50)
      ] ++
      ["a", "abc", "abcd", "abcde"] ++
      [
        ~c"abc",
        ~c"abcd",
        ~c"abcde",
        [1, 2, :a, 3],
        [1 | 2],
        [300, 1],
        [1, -1],
        ["" | ""],
        [1, 2, 3, 4 | :a]
      ] ++
      [
        &:lists.map/2,
        &String.upcase/1,
        {&:erlang.self/0, 1},
        binary_part(String.duplicate("ab", 100), 3, 90)
      ]
  end

  defp maps do
    [
      %{},
      %{a: 1},
      %{a: 1, b: 2},
      %{x: %{y: 1}, z: []},
      {%{a: :b}, :c},
      %{[] => []},
      %{1 => :a, 1.0 => :b}
    ] ++
      [
        Map.new(1..100, &{&1, &1 * &1}),
        Map.new(1..33, &{{&1, :a}, [&1]}),
        [%{}, %{}],
        %{%{1 => 2} => %{3 => %{}}}
      ]
  end

  defp deep do
    [
      List.duplicate(:a, 20_000),
      Enum.reduce(1..20_000, [], &{&1, &2}),
      Enum.reduce(1..20_000, [], &[&2, &1]),
      Enum.reduce(1..2_000, 0, &%{&1 => &2})
    ]
  end
end
