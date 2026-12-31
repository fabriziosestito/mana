defmodule Conf.Timer do
  @moduledoc """
  The timer BIFs with the options argument: relative, absolute, a deadline
  that has passed, and a bad option. The program prints no times.
  """

  def go do
    ref = :erlang.start_timer(1, self(), :relative, [])
    :erlang.display(wait(ref))

    at = :erlang.monotonic_time(:millisecond) + 30
    ref = :erlang.start_timer(at, self(), :absolute, [{:abs, true}])
    :erlang.display(wait(ref))
    :erlang.display(:erlang.monotonic_time(:millisecond) >= at)

    past = :erlang.monotonic_time(:millisecond) - 1
    ref = :erlang.start_timer(past, self(), :past, [{:abs, true}])
    :erlang.display(wait(ref))

    at = :erlang.monotonic_time(:millisecond) + 10
    :erlang.send_after(at, self(), :plain, [{:abs, true}])

    receive do
      m -> :erlang.display(m)
    end

    # cancel_timer/2: the result, no result, and the result as a message.
    ref = :erlang.start_timer(60_000, self(), :x)
    left = :erlang.cancel_timer(ref, [])
    :erlang.display(is_integer(left) and left > 0 and left <= 60_000)
    :erlang.display(:erlang.cancel_timer(ref, []))
    :erlang.display(:erlang.cancel_timer(ref, [{:info, false}]))
    :erlang.display(:erlang.cancel_timer(ref, [{:async, true}, {:info, false}]))
    :erlang.display(:erlang.cancel_timer(ref, [{:async, true}]))

    receive do
      {:cancel_timer, ^ref, result} -> :erlang.display({:cancelled, result})
    end

    # timer:tc/2 takes an argument list or a time unit.
    for a <- [[], :native, :microsecond, :millisecond, :second, 1000] do
      {time, result} = :timer.tc(fn -> {:ran, a} end, a)
      :erlang.display({is_integer(time) and time >= 0, result})
    end

    {time, :slept} = :timer.tc(fn -> sleep(20) end, :millisecond)
    :erlang.display(time >= 20 and time < 5000)
    {time, :slept} = :timer.tc(&sleep/1, [20])
    :erlang.display(time >= 20_000)
    :erlang.display(bad_unit(:nope))

    :erlang.display(bad([{:abs, :maybe}]))
    :erlang.display(bad([:nope]))
    :erlang.display(length(many(3000, [])))
    :ok
  end

  # start_timer allocates, so the accumulator must survive a collection.
  defp many(0, acc), do: Enum.map(acc, fn {n, ref} -> {n, :erlang.cancel_timer(ref)} end)
  defp many(n, acc), do: many(n - 1, [{n, :erlang.start_timer(60_000, self(), {:m, n})} | acc])

  defp wait(ref) do
    receive do
      {:timeout, ^ref, msg} -> msg
    after
      5000 -> :lost
    end
  end

  defp sleep(ms) do
    receive do
    after
      ms -> :slept
    end
  end

  defp bad_unit(unit) do
    :timer.tc(fn -> :erlang.display(:called) end, unit)
  catch
    :error, reason -> reason
  end

  defp bad(opts) do
    :erlang.start_timer(1, self(), :x, opts)
  catch
    :error, reason -> reason
  end
end
