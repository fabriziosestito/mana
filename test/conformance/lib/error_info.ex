defmodule Conf.ErrorInfo do
  @moduledoc """
  Conformance program for the position of a JSON error, which Elixir reads from
  the `error_info` in the stacktrace, and for `:erlang.error/3`.
  """

  def go do
    for text <- [
          ~s({"a": }),
          ~s({"a" 1}),
          ~s([1, 2,, 3]),
          ~s([1, 2),
          ~s("abc),
          ~S("a\x"),
          ~S("\uD800\u0041"),
          ~s({"a": tru}),
          <<"[", ?", 255, ?", "]">>,
          <<?", "abcdefghijkl", 195, "(", ?">>,
          "  @",
          "",
          "1 2",
          "[1.e3]"
        ] do
      IO.inspect({text, JSON.decode(text)})
      IO.inspect(catching(fn -> JSON.decode!(text) end))
    end

    # The position survives the collections of a long document.
    long = "[" <> String.duplicate(~s({"key": [1, 2.5, "text"]}, ), 20_000) <> "?]"
    IO.inspect(JSON.decode(long))

    info = %{cause: %{position: 3}, module: __MODULE__}
    IO.inspect(frame(fn -> failing([1], error_info: info) end))
    IO.inspect(frame(fn -> failing(:none, [{:error_info, info}]) end))
    IO.inspect(frame(fn -> failing([1, 2], []) end))
  end

  def failing(args, options), do: :erlang.error({:failed, args}, args, options)

  defp frame(fun) do
    fun.()
  catch
    :error, reason ->
      [{module, function, args, location} | _] = __STACKTRACE__
      {reason, module, function, args, location[:error_info]}
  end

  defp catching(fun) do
    fun.()
  rescue
    error -> Exception.message(error)
  end
end
