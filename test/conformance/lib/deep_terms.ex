defmodule Conf.DeepTerms do
  @moduledoc """
  Conformance program for terms of 100,000 levels. No operation may use the stack
  of the process for the levels.
  """

  @levels 100_000

  def go do
    # A tuple, the head of a list, and the value and the key of a map.
    kinds = [
      tuple: <<104, 1>>,
      head: <<108, 1::32>>,
      value: <<116, 1::32, 97, 0>>,
      key: <<116, 1::32>>
    ]

    for {kind, open} <- kinds, do: IO.inspect({kind, round_trip(kind, open)})

    # Input that ends too early, or that is not valid at the last level.
    for {_, open} <- kinds, rest <- [<<>>, <<255>>, <<104>>] do
      bytes = <<131, String.duplicate(open, @levels)::binary, rest::binary>>
      IO.inspect(catching(fn -> :erlang.binary_to_term(bytes) end))
    end

    for open <- [<<113>>, <<88>>, <<90, 0, 1>>, <<110>>] do
      bytes = <<131, String.duplicate(open, @levels)::binary>>
      IO.inspect(catching(fn -> :erlang.binary_to_term(bytes) end))
    end

    # A term that claims more items than the input has.
    for bytes <- [<<131, 108, -1::32, 97, 1>>, <<131, 105, -1::32, 97, 1>>, <<131, 116, -1::32>>] do
      IO.inspect(catching(fn -> :erlang.binary_to_term(bytes) end))
    end

    for term <- [
          {},
          [],
          %{},
          {[]},
          [{}],
          [1 | 2],
          [[], [] | {}],
          %{%{} => {}},
          {1, [2, {3}], %{4 => [5]}}
        ] do
      IO.inspect({term, :erlang.binary_to_term(:erlang.term_to_binary(term)) === term})
    end

    IO.inspect(:erlang.binary_to_term(<<131, 108, 0::32, 97, 7>>))
    IO.inspect(:erlang.binary_to_term(<<131, 104, 2, 104, 0, 97, 7, 99>>, [:used]))
  end

  defp round_trip(kind, open) do
    close = if kind in [:value, :tuple], do: "", else: String.duplicate(close(kind), @levels)
    bytes = <<131, String.duplicate(open, @levels)::binary, 97, 5, close::binary>>
    other = <<131, String.duplicate(open, @levels)::binary, 97, 6, close::binary>>
    term = :erlang.binary_to_term(bytes)
    again = :erlang.binary_to_term(bytes)
    larger = :erlang.binary_to_term(other)
    :erlang.garbage_collect()
    me = self()
    send(me, {:sent, term})
    sent = receive(do: ({:sent, sent} -> sent))
    :persistent_term.put(kind, term)

    [
      :erlang.term_to_binary(term) == bytes,
      :erlang.external_size(term) == byte_size(bytes),
      term === again,
      term == again,
      term === larger,
      term < larger,
      larger < term,
      sent === term,
      :persistent_term.get(kind) === again,
      levels(kind, sent, 0)
    ]
  end

  # The nil at the end of each list, and the value of each key.
  defp close(:head), do: <<106>>
  defp close(:key), do: <<97, 0>>

  defp levels(_, 5, n), do: n
  defp levels(:tuple, {t}, n), do: levels(:tuple, t, n + 1)
  defp levels(:head, [t], n), do: levels(:head, t, n + 1)
  defp levels(:value, %{0 => t}, n), do: levels(:value, t, n + 1)
  defp levels(:key, map, n), do: levels(:key, hd(Map.keys(map)), n + 1)

  defp catching(fun) do
    fun.()
  rescue
    error -> error.__struct__
  end
end
