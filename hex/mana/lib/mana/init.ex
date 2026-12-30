defmodule Mana.Init do
  @moduledoc """
  The process `init` of a native binary, as far as it concerns applications.

  The runtime calls `start/0` before the entry function if the program can call
  `application_controller`. The process starts the controller of OTP. At
  `init:stop/0,1` it lets the controller stop the applications, and then ends
  the program. When the controller ends because of a permanent application, it
  ends the program as `init` of BEAM does.
  """

  # The task generates it.
  @compile {:no_warn_undefined, Mana.Applications}

  @doc false
  def start do
    caller = self()

    init =
      spawn(fn ->
        Process.flag(:trap_exit, true)
        true = :erlang.register(:init, self())
        init = self()
        controller = spawn_link(fn -> controller(init) end)

        receive do
          {^controller, :started} -> send(caller, {init, :started})
        end

        loop(controller)
      end)

    receive do
      {^init, :started} -> :ok
    end
  end

  # `application_controller:start/1` reads the configuration files and creates
  # the table, which the runtime did.
  defp controller(init) do
    true = :erlang.register(:application_controller, self())
    Process.flag(:trap_exit, true)
    Process.put(:"$ancestors", [init])
    Process.put(:"$initial_call", {:application_controller, :start, 1})
    send(init, {self(), :started})
    name = {:local, :application_controller}
    :gen_server.enter_loop(:application_controller, [], Mana.Applications.state(), name)
  end

  defp loop(controller) do
    receive do
      {:stop, {:stop, status}} ->
        # The exit signal of a parent. A later stop changes nothing.
        send(controller, {:EXIT, self(), :shutdown})

        receive do
          {:EXIT, ^controller, _reason} -> :ok
        end

        # It closes the open tables of `dets` and the logs of `disk_log`.
        if Process.whereis(:kernel_safe_sup) do
          :gen_server.stop(:kernel_safe_sup, :shutdown, :infinity)
        end

        flush_logger()
        :erlang.halt(status)

      {:EXIT, ^controller, reason} ->
        # The time that BEAM gives other processes to write their output.
        Process.sleep(500)
        slogan = ~c"Kernel pid terminated (application_controller) (~0tp)"
        :erlang.halt(:lists.flatten(:io_lib.format(slogan, [reason])))

      _ ->
        loop(controller)
    end
  end

  # The name of the module `Mana.Logger` would keep it in every program.
  defp flush_logger do
    if logger = Process.whereis(:mana_logger) do
      monitor = Process.monitor(logger)
      send(logger, {:flush, self()})

      receive do
        {^logger, :flushed} -> :ok
        {:DOWN, ^monitor, _, _, _} -> :ok
      end
    end
  end
end
