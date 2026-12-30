defmodule Conf.Missing do
  @moduledoc """
  A call of a function that does not exist raises an error.
  """

  @compile {:no_warn_undefined, [{Conf.Fib, :nope, 1}, Conf.NoSuchModule]}

  def go do
    IO.inspect(attempt(fn -> Conf.Fib.nope(IO.inspect(1)) end))
    IO.inspect(attempt(fn -> Conf.NoSuchModule.run() end))
    IO.inspect(attempt(fn -> plain() end))
    fun = &Conf.NoSuchModule.run/2
    IO.inspect(attempt(fn -> fun.(1, 2) end))

    try do
      Conf.NoSuchModule.run()
    rescue
      _ in UndefinedFunctionError -> IO.puts("rescued")
    end

    {pid, ref} = spawn_monitor(fn -> exit(attempt(fn -> plain() end)) end)

    receive do
      {:DOWN, ^ref, :process, ^pid, reason} -> IO.inspect(reason)
    end
  end

  defp plain, do: Conf.NoSuchModule.other()

  defp attempt(fun) do
    fun.()
  catch
    class, reason -> {class, reason}
  end
end
