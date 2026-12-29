defmodule Conf.Signals do
  @moduledoc "System.trap_signal/3, :os.set_signal/2 and :erl_signal_server."

  defmodule Handler do
    @behaviour :gen_event
    def init({pid, _swapped}), do: {:ok, pid}

    def handle_event(event, pid) do
      send(pid, {:event, event})
      {:ok, pid}
    end

    def handle_call(_request, pid), do: {:ok, :ok, pid}
  end

  def go do
    me = self()
    {:ok, id} = System.trap_signal(:sigusr2, fn -> send(me, :usr2) && :ok end)
    show(is_reference(id))
    show(System.trap_signal(:sigusr2, :named, fn -> send(me, :named) && :ok end))
    show(System.trap_signal(:sigusr2, :named, fn -> :ok end))
    kill("USR2")
    show(Enum.sort([next(), next()]))
    show(System.untrap_signal(:sigusr2, id))
    show(System.untrap_signal(:sigusr2, id))
    kill("USR2")
    show(next())
    show(System.untrap_signal(:sigusr2, :named))

    show(:os.set_signal(:sigusr2, :ignore))
    kill("USR2")
    show(:os.set_signal(:sighup, :handle))
    show(catching(fn -> :os.set_signal(id(:sigzork), :handle) end))
    show(catching(fn -> :os.set_signal(:sighup, id(:zork)) end))
    show(catching(fn -> System.trap_signal(id(:sigzork), fn -> :ok end) end))

    server = :erl_signal_server
    show(:gen_event.swap_sup_handler(server, {:erl_signal_handler, []}, {Handler, me}))
    # The first handler of BEAM would end the program.
    for name <- ["TERM", "HUP", "USR1", "QUIT"] do
      kill(name)
      show(next())
    end
  end

  defp kill(name) do
    {_, 0} = System.cmd("kill", ["-" <> name, System.pid()])
  end

  defp next do
    receive do
      m -> m
    after
      5000 -> :none
    end
  end

  defp catching(f) do
    f.()
  rescue
    e -> e.__struct__
  end

  # Keeps the value unknown to the compiler.
  defp id(x), do: :erlang.binary_to_term(:erlang.term_to_binary(x))
  defp show(x), do: IO.inspect(x)
end

defmodule SignalEnd do
  @moduledoc "A program that a signal ends."

  def main do
    IO.puts("before")
    # The program ends while a process computes and while all of them wait.
    if System.get_env("SIGNAL_BUSY"), do: spawn(fn -> loop(0) end)
    System.cmd("kill", ["-" <> System.fetch_env!("SIGNAL_NAME"), System.pid()])
    Process.sleep(:infinity)
  end

  defp loop(n), do: loop(n + 1)
end
