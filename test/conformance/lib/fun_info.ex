defmodule Conf.FunInfo do
  @moduledoc """
  Conformance program for `:erlang.fun_info/1,2` and the text of a fun.
  """

  def go do
    for fun <- funs(1, "b") ++ :conf_funs.funs(1, [2]) do
      IO.inspect(fun)
      IO.inspect(Function.info(fun), limit: :infinity)
      IO.inspect(for item <- [:index, :new_uniq, :refc, :pid], do: Function.info(fun, item))
      IO.inspect(:erlang.fun_info_mfa(fun))
      IO.puts(:erlang.fun_to_list(fun))
      :io.format("~p ~w~n", [fun, {fun}])
    end

    IO.inspect(:conf_funs.named(1, [2]))

    # A fun of the standard library, and one with a large environment.
    [stream] = Stream.map([1], &triple/1).funs
    IO.inspect({Function.info(stream, :module), Function.info(stream, :arity)})
    big = Enum.to_list(1..2_000)
    env = for i <- 1..50, do: Function.info(fn -> {i, big} end, :env)
    IO.inspect(Enum.all?(Enum.with_index(env, 1), fn {e, i} -> e == {:env, [big, i]} end))

    for bad <- [fn -> :erlang.fun_info(1) end, fn -> :erlang.fun_info(&go/0, :nosuch) end] do
      try do
        bad.()
      rescue
        error -> IO.inspect(error.__struct__)
      end
    end
  end

  def funs(a, b) do
    k = a + 1
    add = fn x -> x + k end
    nested = fn x -> fn y -> {x, y, a, add} end end
    in_list = for i <- [1, 2], do: fn -> {i, b} end

    [
      add,
      fn -> {b, k, a} end,
      &triple/1,
      &Kernel.+(&1, k),
      nested,
      nested.(3),
      fn
        0 -> 0
        n -> n - 1
      end,
      fn x, y, z -> {x, y, z} end,
      &Conf.FunInfo.funs/2,
      (&String.length/1) | in_list
    ]
  end

  def triple(x), do: x * 3
end
