defmodule Conf.Exc do
  @moduledoc """
  Conformance program for exceptions. It checks caught throw, exit, and
  error, nested try, re-raise on unmatched catch clauses, cross-function
  failures, badfun, case_clause, and after blocks. It uses only the Elixir
  `catch class, reason` form, so the printed reasons are plain terms.
  """

  def go do
    # the three classes, caught
    :erlang.display(catcher(fn -> :erlang.throw(:ball) end))
    :erlang.display(catcher(fn -> :erlang.exit(:normal_ish) end))
    :erlang.display(catcher(fn -> :erlang.error(:boom) end))

    # No exception: the body value flows through.
    :erlang.display(catcher(fn -> 42 end))

    # Reasons that carry heap data survive the catch. GC scans eternal refs.
    :erlang.display(catcher(fn -> :erlang.throw({:data, [1, 2, 3]}) end))

    # Nested: the inner try catches only :specific. Others pass to the outer try.
    :erlang.display(nested(:specific))
    :erlang.display(nested(:other))

    # Failures raised by the machine, not by user code.
    :erlang.display(catcher(fn -> one_only(2) end))
    :erlang.display(catcher(fn -> case 7 do 1 -> :one end end))
    :erlang.display(catcher(fn -> not_a_fun() end))

    bad_calls(&:lists.reverse/1)

    # after runs on both paths.
    :erlang.display(with_after(fn -> :fine end))
    :erlang.display(with_after(fn -> :erlang.throw(:oops) end))

    # The culprit of a runtime error is a fresh term. It survives collections.
    caught = catcher(fn -> :erlang.map_get({:k, build(20)}, %{a: 1}) end)
    :erlang.display(churn(3000, 0))
    :erlang.display(caught)

    reraises()
  end

  # :erlang.raise/3 keeps the class and the reason.
  defp reraises do
    for {class, reason} <- [error: {:young, build(3)}, throw: :ball, exit: {:shutdown, 1}] do
      f = fn -> :erlang.raise(class, reason, []) end
      :erlang.display(catcher(f))
      :erlang.display(catcher(fn -> reraise(f) end))
      :erlang.display(catcher(fn -> reraise_new(f, class) end))
    end

    IO.inspect(catcher(fn -> reraise(fn -> raise "boom" end) end))
    IO.inspect(catcher(fn -> reraise(fn -> :erlang.binary_to_atom(1) end) end))
    IO.inspect(catcher(fn -> rescue_reraise() end))

    after_fun = fn _ -> IO.puts("after") end

    for f <- [fn _ -> raise "in" end, fn _ -> throw(:ball) end, fn _ -> exit(:bye) end] do
      resource = Stream.resource(fn -> 1 end, &{[&1], &1 + 1}, after_fun)
      IO.inspect(catcher(fn -> Enum.each(resource, f) end))
      transform = Stream.transform(1..3, fn -> 0 end, &{[&1], &2}, after_fun)
      IO.inspect(catcher(fn -> Enum.each(transform, f) end))
      failing = Stream.resource(fn -> 1 end, f, after_fun)
      IO.inspect(catcher(fn -> Enum.to_list(failing) end))
      chunks = File.stream!(__ENV__.file, 64)
      IO.inspect(catcher(fn -> Enum.each(chunks, f) end))
    end
  end

  defp reraise(f) do
    f.()
  catch
    class, reason -> :erlang.raise(class, reason, __STACKTRACE__)
  end

  defp reraise_new(f, class) do
    f.()
  catch
    _, reason -> :erlang.raise(class, {:new, build(2), reason}, __STACKTRACE__)
  end

  defp rescue_reraise do
    raise ArgumentError, "first"
  rescue
    e -> reraise RuntimeError, [message: "again: " <> e.message], __STACKTRACE__
  end

  # The reason of a bad fun call holds the fun and the arguments.
  defp bad_calls(f1) do
    list = build(3)

    for call <- [
          fn -> f1.() end,
          fn -> f1.(1, list) end,
          fn -> f1.(1, 2, 3, list, 5) end,
          fn -> f1.(1, 2, 3, 4, 5, 6, list) end,
          fn -> :erlang.apply(f1, []) end,
          fn -> :erlang.apply(f1, [1, list]) end,
          fn -> :erlang.apply(f1, [1 | 2]) end,
          fn -> :erlang.apply(:nope, [1, 2]) end,
          fn -> :erlang.apply(:nope, [1 | 2]) end,
          fn -> :erlang.apply(list, []) end,
          fn -> not_a_fun(list) end,
          fn -> :timer.tc(f1, []) end,
          fn -> :timer.tc(:nope, :second) end,
          fn -> :maps.update_with(:a, f1, %{a: 1}) end,
          fn -> :maps.update_with(:a, fn -> 1 end, %{a: 1}) end,
          fn -> :maps.update_with(:b, :nope, 0, %{a: 1}) end,
          fn -> :maps.merge_with(f1, %{a: 1}, %{a: 2}) end
        ] do
      :erlang.display(catcher(call))
    end

    # BEAM logs the crash to standard output.
    :logger.set_primary_config(:level, :none)
    {pid, ref} = :erlang.spawn_opt(f1, [:monitor])

    receive do
      {:DOWN, ^ref, :process, ^pid, reason} -> :erlang.display(without_stack(reason))
    end

    :erlang.display(catcher(fn -> :erlang.spawn(:nope) end))
    :erlang.display(catcher(fn -> :erlang.spawn_monitor(f1) end))
  end

  defp without_stack({reason, stack}) when is_list(stack), do: reason
  defp without_stack(reason), do: reason

  defp not_a_fun(f), do: f.(1)

  defp build(0), do: []
  defp build(n), do: [n | build(n - 1)]

  defp churn(0, acc), do: acc
  defp churn(n, acc), do: churn(n - 1, acc + length(build(100)))

  defp catcher(f) do
    try do
      f.()
    catch
      class, reason -> {:caught, class, reason}
    end
  end

  defp nested(x) do
    try do
      try do
        :erlang.throw(x)
      catch
        :throw, :specific -> :inner_got_it
      end
    catch
      class, reason -> {:outer, class, reason}
    end
  end

  defp one_only(1), do: :one

  defp not_a_fun do
    f = 17
    f.(1)
  end

  defp with_after(f) do
    try do
      try do
        f.()
      after
        :erlang.display(:after_ran)
      end
    catch
      class, reason -> {:after_caught, class, reason}
    end
  end
end
