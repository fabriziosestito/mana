defmodule Conf.Raise do
  @moduledoc """
  What a handler does with an exception and its stacktrace: the message, the
  blame, the formats, and a raise again. The frames differ from BEAM, so the
  program prints only what does not depend on them, and checks their shape.
  """

  defmodule Plain do
    defexception [:value]
    def message(e), do: "plain " <> inspect(e.value)
  end

  defmodule Broken do
    defexception [:value]
    def message(_), do: raise("message/1 raised")
  end

  defmodule NoText do
    defexception [:value]
    def message(e), do: e.value
  end

  def go do
    name = Enum.join(["wor", "ld"])

    show(:literal, fn -> raise "literal" end)
    show(:literal, fn -> literal(1, 2) end)
    show(:interpolated, fn -> interpolated(name) end)
    show(:module, fn -> module(ArgumentError) end)
    show(:module, fn -> raise ArithmeticError end)
    show(:options, fn -> raise ArgumentError, message: "with options" end)
    show(:options, fn -> raise ArgumentError, "with " <> name end)
    show(:struct, fn -> build(Plain, %{value: name}) end)
    show(:struct, fn -> raise %RuntimeError{message: name} end)
    show(:broken, fn -> build(Broken, %{value: 1}) end)
    show(:no_text, fn -> build(NoText, %{value: 1}) end)
    show(:reraise, fn -> again(name) end)
    show(:reraise, fn -> again_new(name) end)
    show(:reraise, fn -> reraise "text", [] end)
    show(:reraise, fn -> reraise "text", [{Conf.Raise, :go, 0, []}] end)
    show(:none, fn -> none(1, 2) end)
    show(:none, fn -> none_with_options(1) end)
    show(:args, fn -> args({1, name}) end)
    show(:args, fn -> too_many({1, name}) end)
    show(:key, fn -> Map.fetch!(%{a: 1}, String.to_atom(name)) end)
    show(:exit, fn -> exit({:bad, name}) end)
    show(:throw, fn -> throw({:ball, name}) end)
    show(:error, fn -> :erlang.error({:badmatch, name}) end)
    in_a_process(name)
    unmatched(name)
    memory(name)
  end

  # The reasons are garbage after the handlers. If they stay, they take 50 MB.
  defp memory(name) do
    before = :erlang.memory(:total)
    for n <- 1..1_000_000, do: caught(n, name)
    :erlang.garbage_collect()
    IO.inspect(:erlang.memory(:total) - before < 40_000_000)
  end

  defp caught(n, name) do
    throw({:found, n, name})
  catch
    {:found, _, _} -> :ok
  end

  # The handlers use the stacktrace and have no clause for these.
  defp unmatched(name) do
    for raise <- [
          fn -> throw({:ball, name}) end,
          fn -> exit({:bad, name}) end,
          fn -> :erlang.error({:odd, name}) end,
          fn -> raise ArgumentError, name end
        ],
        handler <- [&rescue_key/1, &catch_one/1, &with_after/1] do
      IO.inspect(
        try do
          handler.(raise)
        rescue
          e in ArgumentError -> e.message
        catch
          kind, value -> {kind, value}
        end
      )

      {pid, monitor} = spawn_monitor(fn -> handler.(raise) end)

      receive do
        {:DOWN, ^monitor, _, ^pid, {reason, [_ | _]}} -> IO.inspect({:with_stacktrace, reason})
        {:DOWN, ^monitor, _, ^pid, reason} -> IO.inspect(reason)
      end
    end
  end

  defp rescue_key(fun) do
    fun.()
  rescue
    e in KeyError -> {e.key, is_list(__STACKTRACE__)}
  end

  defp catch_one(fun) do
    fun.()
  catch
    :throw, :one -> __STACKTRACE__
    :exit, {:one, _} -> __STACKTRACE__
  end

  defp with_after(fun) do
    fun.()
  catch
    :throw, :one -> __STACKTRACE__
  after
    IO.puts("after")
  end

  defp literal(_, _), do: raise("literal")
  defp interpolated(name), do: raise("hello #{name}")
  defp module(m), do: raise(m)
  defp build(m, fields), do: raise(struct(m, fields))
  defp none(a, _), do: :erlang.error({:none, a}, :none)

  defp none_with_options(a),
    do: :erlang.error({:none, a}, :none, error_info: %{module: Exception})

  defp args(a), do: :erlang.error({:args, a}, [a])
  defp too_many(a), do: :erlang.error({:args, a}, [a, [1], "x"], [])

  defp again(name) do
    interpolated(name)
  rescue
    e -> reraise e, __STACKTRACE__
  end

  defp again_new(name) do
    interpolated(name)
  rescue
    e -> reraise Plain, [value: e], __STACKTRACE__
  end

  defp show(label, f) do
    f.()
  rescue
    e ->
      trace = __STACKTRACE__
      IO.puts("#{label}: #{without_trace(Exception.message(e))}")
      report(:error, e, trace)
      {blamed, blamed_trace} = Exception.blame(:error, e, trace)
      IO.puts("  blamed: #{without_trace(Exception.message(blamed))}")
      report(:error, blamed, blamed_trace)
  catch
    kind, reason ->
      IO.puts("#{label}: #{kind}")
      report(kind, reason, __STACKTRACE__)
  end

  # The message of an exception whose message/1 raises ends with a stacktrace.
  defp without_trace(message), do: hd(String.split(message, "Stacktrace:"))

  defp report(kind, reason, trace) do
    IO.puts("  banner: #{without_trace(Exception.format_banner(kind, reason, trace))}")
    [first | _] = String.split(Exception.format(kind, reason, trace), "\n")
    IO.puts("  format: #{first}")
    IO.puts("  trace: #{valid?(trace)}")
  end

  defp valid?(trace) do
    is_binary(Exception.format_stacktrace(trace)) and Enum.all?(trace, &frame?/1)
  end

  defp frame?({f, args, info}), do: is_function(f) and arity?(args) and is_list(info)

  defp frame?({m, f, args, info}),
    do: is_atom(m) and is_atom(f) and arity?(args) and is_list(info)

  defp frame?(_), do: false
  defp arity?(args), do: is_integer(args) or is_list(args)

  # The reason of the exit holds the stacktrace.
  defp in_a_process(name) do
    :logger.set_primary_config(:level, :none)
    {pid, ref} = spawn_monitor(fn -> interpolated(name) end)

    receive do
      {:DOWN, ^ref, :process, ^pid, {e, trace}} -> IO.inspect({e, valid?(trace)})
    end
  end
end
