defmodule Conf.Logging do
  @moduledoc false

  require Logger

  def go do
    {:ok, config} = :logger.get_handler_config(:default)
    {Logger.Formatter, _} = config.formatter
    formatter = Logger.Formatter.new(format: "$metadata[$level] $message\n", metadata: [:who, :n])
    :ok = :logger.update_handler_config(:default, :formatter, formatter)
    levels()
    messages()
    metadata()
    Logger.flush()
  end

  defp levels do
    show(Logger.level())
    show(Logger.levels())
    show(for a <- [:debug, :info, :error], do: Logger.compare_levels(a, :info))
    show({Logger.flush(), Logger.enabled?(self()), Logger.get_module_level(__MODULE__)})
    show(Logger.configure(level: :warning))
    show({Logger.level(), :logger.allow(:info, __MODULE__), :logger.allow(:error, __MODULE__)})
    Logger.info("not visible")
    Logger.warning("visible")
    show(Logger.put_module_level(__MODULE__, :debug))
    show(Logger.get_module_level([__MODULE__, Enum]))
    Logger.debug("visible for the module")
    show(Logger.delete_module_level(__MODULE__))
    Logger.debug("not visible")
    show(Logger.configure(level: :debug))
    show(Logger.put_process_level(self(), :error))
    show(Logger.get_process_level(self()))
    Logger.warning("not visible in the process")
    Task.await(Task.async(fn -> Logger.warning("visible in another process") end))
    show(Logger.delete_process_level(self()))
    show(Logger.disable(self()))
    Logger.error("not visible")
    show(Logger.enable(self()))
  end

  defp messages do
    Logger.info("text")
    Logger.info(["io", ?d, "ata"])
    Logger.info(fn -> {"lazy", n: 1} end)
    Logger.notice(a: 1, b: "two")
    Logger.critical(%{a: 1})
    Logger.log(:alert, "alert")
    :logger.error("~p and ~s", [{:a, 1}, "text"])
    :logger.info(~c"list ~w", [~c"abc"])
    :logger.warning(%{what: :report})
    :error_logger.error_msg("old ~p", [:api])
  end

  defp metadata do
    show(Logger.metadata())
    show(Logger.metadata(who: "me", n: 2))
    Logger.info("with metadata")
    Logger.info("with more", who: "you")
    show(Enum.sort(Logger.metadata()))
    show(Logger.reset_metadata(n: 3))
    show(:logger.get_process_metadata())
    show(Logger.metadata(n: nil))
    show(Logger.reset_metadata())
  end

  def show(value) do
    # The handler writes to the same device from another process.
    Logger.flush()
    IO.inspect(value)
  end
end
