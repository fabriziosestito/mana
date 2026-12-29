defmodule Conf.Funs do
  @moduledoc """
  Conformance program for closures. It checks anonymous funs, captures,
  funs as arguments, fun references (`&f/1`), and closures that return
  closures.
  """

  def go do
    double = fn x -> x * 2 end
    :erlang.display(double.(21))

    k = 10
    add_k = fn x -> x + k end
    :erlang.display(add_k.(5))

    :erlang.display(my_map([1, 2, 3], double))
    :erlang.display(my_map([1, 2, 3], &triple/1))

    make_adder = fn n -> fn x -> x + n end end
    add3 = make_adder.(3)
    :erlang.display(add3.(4))
    :erlang.display(my_map([10, 20], make_adder.(1)))

    pick = fn
      {:a, x} -> x
      {:b, x} -> x * 2
    end

    :erlang.display(pick.({:a, 7}))
    :erlang.display(pick.({:b, 7}))
    external()
    unicode_names(1)
  end

  defp external do
    made = :erlang.make_fun(:lists, :map, 2)
    funs = [&:lists.map/2, &Enum.map/2, &:nosuch."a b"/3, &:erlang.+/2, made]

    for f <- funs do
      :erlang.display(f)
      :erlang.display(:erlang.fun_to_list(f))
      :io.format("~p ~w~n", [f, f])
      IO.puts(inspect(f))
      :erlang.display(:erlang.fun_info_mfa(f))
      for i <- [:module, :name, :arity, :type, :env], do: :erlang.display(:erlang.fun_info(f, i))
    end

    :erlang.display(made === (&:lists.map/2))
    :erlang.display(%{(&:lists.map/2) => 1}[made])
    :erlang.display(Enum.sort([&:lists.nth/2, made, &:erlang.abs/1, &:lists.foldl/3]))
    :erlang.display(fn x -> x end < made)
    :erlang.display(:erlang.fun_info(made))
    :erlang.display(is_binary(inspect(fn x -> x end)))
    :erlang.display(made.(fn x -> x + 1 end, [1, 2]))

    try do
      :erlang.fun_info(made, :nosuch)
    rescue
      ArgumentError -> :erlang.display(:badarg)
    end
  end

  defp unicode_names(été) do
    naïve = été + 1
    日本 = fn λ -> λ + naïve end
    :erlang.display(日本.(été))
  end

  defp triple(x), do: x * 3

  defp my_map([], _f), do: []
  defp my_map([h | t], f), do: [f.(h) | my_map(t, f)]
end
