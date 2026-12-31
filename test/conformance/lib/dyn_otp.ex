defmodule Conf.DynOtp do
  @moduledoc """
  Calls of OTP functions whose name only the run knows.
  """

  @week {:calendar, :iso_week_number}

  def go do
    {m, f} = @week
    IO.inspect(apply(m, f, [{2026, 1, 1}]))
    IO.inspect(by_name(:calendar, "is_leap_year", [2024]))
    IO.inspect(literal("day_of_the_week", {2026, 12, 30}))
    IO.inspect(module_of_args("last_day_of_the_month", [2024, 2]))
    IO.inspect(by_name(:queue, "len", [:queue.from_list([1, 2, 3])]))

    IO.inspect(
      try do
        by_name(:calendar, "no_such_function", [])
      rescue
        e in UndefinedFunctionError -> {e.module, e.function, e.arity}
      end
    )
  end

  defp by_name(module, name, args), do: apply(module, String.to_atom(name), args)

  defp literal(name, date), do: apply(:calendar, String.to_atom(name), [date])

  defp module_of_args(name, args), do: apply(:calendar, String.to_atom(name), args)
end
