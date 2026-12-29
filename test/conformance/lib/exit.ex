defmodule Conf.Exit do
  @moduledoc """
  The ends of a program. A test runs every case in `cases/0` and compares the
  output and the exit status.
  """
  @cases ~w(halt halt0 halt3 halt_noflush halt_other_process halt_bad stop stop4
            normal shutdown shutdown_term shutdown2 exit_foo raise throw
            linked_crash linked_normal)

  def cases, do: @cases

  def go, do: run(System.get_env("MANA_CONF_EXIT", "return"))

  defp run("return"), do: IO.puts("returns")
  defp run("halt"), do: System.halt()
  defp run("halt0"), do: puts_then(fn -> System.halt(0) end)
  defp run("halt3"), do: puts_then(fn -> System.halt(3) end)

  defp run("halt_noflush") do
    IO.write("no newline")
    :erlang.halt(5, [{:flush, true}])
  end

  defp run("halt_other_process") do
    spawn(fn -> System.halt(6) end)
    Process.sleep(:infinity)
  end

  defp run("halt_bad") do
    for f <- [
          fn -> :erlang.halt(-1) end,
          fn -> :erlang.halt(:foo) end,
          fn -> :erlang.halt(0, [:foo]) end,
          fn -> :erlang.halt(0, :foo) end
        ] do
      IO.inspect(catch_error(f))
    end
  end

  defp run("stop"), do: puts_then(fn -> :init.stop() end, &wait/0)

  defp run("stop4") do
    puts_then(fn -> :init.stop(4) end, &wait/0)
  end

  defp run("normal"), do: puts_then(fn -> exit(:normal) end)
  defp run("shutdown"), do: puts_then(fn -> exit(:shutdown) end)
  defp run("shutdown_term"), do: puts_then(fn -> exit({:shutdown, :foo}) end)
  defp run("shutdown2"), do: puts_then(fn -> exit({:shutdown, 2}) end)
  defp run("exit_foo"), do: puts_then(fn -> exit(:foo) end)
  defp run("raise"), do: puts_then(fn -> raise "boom" end)
  defp run("throw"), do: puts_then(fn -> throw(:x) end)
  defp run("linked_crash"), do: puts_then(fn -> spawn_link(fn -> exit(:bye) end) end, &wait/0)

  defp run("linked_normal") do
    puts_then(fn -> spawn_link(fn -> exit(:normal) end) end, fn -> Process.sleep(50) end)
  end

  defp puts_then(f, after_f \\ fn -> :ok end) do
    IO.puts("before")
    f.()
    after_f.()
    IO.puts("after")
  end

  defp wait, do: Process.sleep(5000)

  defp catch_error(f) do
    f.()
  rescue
    e -> e.__struct__
  end
end
