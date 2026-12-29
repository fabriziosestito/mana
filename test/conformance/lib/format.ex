defmodule Conf.Format do
  @moduledoc """
  io_lib, compiled from the source of OTP: every directive, the quoting of
  strings and atoms, line breaks of ~p, and the errors for a bad format.
  """

  def go do
    for term <- terms(), f <- [~c"~p", ~c"~w", ~c"~tp", ~c"~tw"], do: show(f, [term])
    for {f, args} <- formats(), do: show(f, args)
    :io.format(~c"~w ~s~n", [1, ~c"two"])
    :io.format(~c"plain~n")
    put_chars()
    :ok
  end

  # Data that is not text prints nothing.
  defp put_chars do
    for data <- [
          <<255>>,
          [<<255>>],
          ["a", <<255>>],
          <<"ab", 0xC3>>,
          [255, ?\n],
          [0xD800],
          [:x],
          :x,
          [<<0xC3>>, <<0xA9>>],
          [<<0xC3>>, 0xA9]
        ] do
      try do
        :erlang.display(:io.put_chars(data))
      rescue
        ArgumentError -> :erlang.display(:badarg)
      end
    end
  end

  # The bytes, so a wrong encoding is visible.
  defp show(f, args) do
    out =
      try do
        :erlang.iolist_to_binary(:unicode.characters_to_binary(:io_lib.format(f, args)))
      rescue
        ArgumentError -> :badarg
      end

    IO.puts([f, " ", inspect(out)])
  end

  defp terms do
    [
      ~c"a\n\t\e\b\v\f\r",
      [127],
      [233, 97],
      ~c"a\"b\\",
      :é,
      :"a b",
      :"it's\\n\n",
      :Foo,
      :日本,
      :else,
      :a@b,
      :"",
      1.5,
      1.0e20,
      1.0e5,
      1.2e-4,
      123_456_789.0,
      9_007_199_254_740_992.0,
      5.0e-324,
      -0.0,
      "ab\"\\c",
      "é",
      "日本",
      <<200, 201>>,
      <<1, 2>>,
      "",
      [0, 65],
      [26085, 26412],
      %{1 => {2, ~c"x"}},
      [a: 1],
      [1 | 2],
      {},
      123_456_789_012_345_678_901_234_567_890,
      Enum.to_list(1..60),
      %{1 => String.duplicate("a", 50), 2 => String.duplicate("b", 50)}
    ]
  end

  defp formats do
    [
      {~c"~s", [[233]]},
      {~c"~ts", [[26085, "é"]]},
      {~c"~s", ["é"]},
      {~c"~s", [:日本]},
      {~c"~s", [[26085]]},
      {~c"~s", [1]},
      {~c"~5s|", ["ab"]},
      {~c"~-5s|", ["ab"]},
      {~c"~5.1s|", ["abc"]},
      {~c"~2s|", ["abc"]},
      {~c"~*s|", [-5, "ab"]},
      {~c"~3c", [65]},
      {~c"~tc", [26085]},
      {~c"~5.2c|", [65]},
      {~c"~.16b ~.16B ~b", [255, 255, 10]},
      {~c"~5.10.0b|", [42]},
      {~c"~5.10.*b|", [?x, 10]},
      {~c"~.16x", [-31, ~c"0x"]},
      {~c"~.16#", [255]},
      {~c"~g", [1.5]},
      {~c"~.3e", [123_456.789]},
      {~c"~10.3f|", [12.0]},
      {~c"~.2f", [1.005]},
      {~c"~.0f", [2.5]},
      {~c"~f", [1]},
      {~c"~3w|", [{:a, "b"}]},
      {~c"~P ~W", [[1, 2, 3, 4, 5], 3, [1, 2, 3, 4, 5], 3]},
      {~c"~0p", [Enum.to_list(1..60)]},
      {~c"~i~w~3n~~", [1, 2]},
      {~c"~q", [1]},
      {~c"~p", []},
      {~c"~p", [1, 2]},
      {~c"a~", []},
      {"é~w", [1]}
    ]
  end
end
