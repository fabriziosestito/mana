defmodule Conf.Captures do
  @moduledoc """
  Variables of a pattern that the pattern does not bind: the keys of maps and
  the sizes of binary segments. The Erlang part is in src/conf_captures.erl.
  """

  def go do
    maps = [%{a: 1}, %{:b => 2, "k" => 3, {1, :b} => 4}, :none]
    IO.inspect(for k <- [:a, :b, "k", {1, :b}, 1.5], do: pinned(maps, k))
    IO.inspect(for n <- 0..5, do: sized(["abcd", "x", 7], n))
    IO.inspect(generator(maps, :b))
    IO.inspect(chunks("abcdef", 2))
    IO.inspect(nested(maps, :b))
    IO.inspect(both([{2, %{x: "abc"}}, {1, %{x: "q"}}, {0, %{}}], :x, 1))
    IO.inspect(computed(["abcd", "abcdefg"], 2))
    IO.inspect(received(:tag, 2))
    IO.inspect(tried(%{a: "xyz"}, :a, 1))
    :conf_captures.go()
  end

  defp pinned(maps, k) do
    Enum.map(maps, fn
      %{^k => v} -> v
      _ -> :none
    end)
  end

  defp sized(bins, n) do
    Enum.map(bins, fn
      <<h::binary-size(^n), _::binary>> -> h
      _ -> :none
    end)
  end

  defp generator(maps, k), do: for(%{^k => v} <- maps, do: v)

  defp chunks(bin, n), do: for(<<c::binary-size(^n) <- bin>>, do: c)

  defp nested(maps, k) do
    f = fn m ->
      fn ->
        case m do
          %{^k => v} -> {k, v}
          _ -> :none
        end
      end
    end

    Enum.map(maps, &f.(&1).())
  end

  defp both(pairs, k, size) do
    Enum.map(pairs, fn
      {n, %{^k => <<h::binary-size(^size), t::binary>>}} -> {n, h, t}
      other -> other
    end)
  end

  defp computed(bins, n) do
    Enum.map(bins, fn
      <<h::binary-size(^n * 3), t::binary>> -> {h, t}
      _ -> :none
    end)
  end

  defp received(k, n) do
    me = self()

    f = fn ->
      send(me, %{k => "abc"})
      send(me, "abc")

      a =
        receive do
          %{^k => v} -> v
        end

      b =
        receive do
          <<h::binary-size(^n), _::binary>> -> h
        end

      {a, b}
    end

    f.()
  end

  defp tried(map, k, n) do
    f = fn m ->
      try do
        Map.get(m, k, m)
      else
        <<h::size(^n)-unit(8), _::binary>> -> h
        %{^k => v} -> v
        _ -> :none
      catch
        _, %{^k => v} -> v
      end
    end

    {f.(map), f.(%{}), f.(%{b: 1})}
  end
end
