defmodule Mana.Logger do
  @moduledoc """
  The start of the logger of OTP and Elixir in a native binary.

  The runtime calls these functions before the entry function if the program
  contains the logger. `start/0` starts the server, so that `config/runtime.exs`
  can use it. After it, `ready/0` adds the handlers that the configuration names.

  A process takes the place of `init`, `kernel_sup`, and the master of the
  application `logger`. It makes the calls that they make at the start of `elixir`
  or of a release. Everything after these calls is the code of OTP and Elixir.
  """

  @doc false
  def start do
    caller = self()

    pid =
      spawn(fn ->
        Process.flag(:trap_exit, true)
        true = :erlang.register(:mana_logger, self())
        {:ok, _} = :logger_server.start_link()
        send(caller, {self(), :done})
        loop()
      end)

    await(pid)
  end

  @doc false
  def ready do
    pid = Process.whereis(:mana_logger)
    send(pid, {:ready, self()})
    await(pid)
  end

  defp await(pid) do
    monitor = Process.monitor(pid)

    receive do
      {^pid, :done} ->
        Process.demonitor(monitor, [:flush])
        :ok

      {:DOWN, ^monitor, _, _, reason} ->
        {:error, reason}
    end
  end

  @doc false
  def flush do
    # The runtime sends the crash of a process to one of these.
    for name <- [:logger, :logger_proxy], Process.whereis(name) do
      try_flush(fn -> :sys.get_state(name) end)
    end

    try_flush(&Logger.flush/0)
  end

  # The program must end even if a process of the logger does not answer.
  defp try_flush(fun) do
    fun.()
  catch
    _, _ -> :ok
  end

  defp add_handlers do
    :ok = :logger.internal_init_logger()
    {:ok, _} = :logger_sup.start_link()
    :ok = :logger.add_handlers(:kernel)
    remove_default()
    {:ok, _, _} = Logger.App.start(:normal, [])
  end

  # `Logger.App` replaces this handler. The process of a handler ends after
  # `remove_handler/1` returns, and until then `logger_sup` rejects a new one with
  # the same name.
  defp remove_default do
    _ = :logger.remove_handler(:default)
    await_end(:default)
  end

  defp await_end(child) do
    if List.keymember?(:supervisor.which_children(:logger_sup), child, 0) do
      Process.sleep(1)
      await_end(child)
    end
  end

  defp loop do
    receive do
      {:ready, from} ->
        add_handlers()
        send(from, {self(), :done})

      # A signal has ended the main process.
      {:halt, status} ->
        flush()
        :erlang.halt(status)

      {:flush, from} ->
        flush()
        send(from, {self(), :flushed})

      _ ->
        :ok
    end

    loop()
  end
end
