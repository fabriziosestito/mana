defmodule Conf.LogHandler do
  @moduledoc false

  require Logger

  # Sends the events to the main process. The stacktraces of BEAM have more
  # entries, so only the first line of a report counts.
  def log(%{level: level, msg: msg, meta: meta}, %{config: %{to: to}}) do
    send(to, {:logged, level, text(msg), Map.take(meta, [:tag])})
  end

  def adding_handler(config) do
    IO.puts("adding")
    {:ok, config}
  end

  def removing_handler(_config), do: IO.puts("removing")

  def changing_config(_, _old, new), do: {:ok, new}

  def filter_log(%{meta: %{skip: true}}, _), do: :stop
  def filter_log(_, _), do: :ignore

  defp text({:string, text}), do: line(text)
  defp text({:report, %{elixir_translation: text}}), do: line(text)

  defp text({:report, report}) when is_list(report),
    do: line(report[:elixir_translation] || inspect(report))

  defp text({:report, report}), do: report
  defp text({format, args}), do: line(:io_lib.format(format, args))

  defp line(text) do
    text
    |> IO.chardata_to_string()
    |> String.replace(~r/#PID<[\d.]+>/, "PID")
    |> String.split("\n")
    |> Enum.take(2)
  end

  defmodule Server do
    @moduledoc false
    use GenServer

    def start_link(name), do: GenServer.start_link(__MODULE__, name, name: name)
    def init(name), do: {:ok, name}
    def handle_info(:crash, _), do: raise("in the server")
    def handle_info({:match, value}, name), do: ^name = value
    def handle_info(message, _), do: {:stop, {:bad, message}, nil}
  end

  def go do
    show(:logger.remove_handler(:default))
    show(:logger.add_handler(:mine, __MODULE__, %{config: %{to: self()}}))
    show(:logger.add_handler(:mine, __MODULE__, %{}))
    show(:logger.add_handler(:other, __MODULE__.None, %{}))
    show(:logger.get_handler_ids())
    show(:logger.add_handler_filter(:mine, :skip, {&__MODULE__.filter_log/2, []}))
    Logger.info("one", tag: 1)
    Logger.info("two", skip: true)
    show(:logger.update_handler_config(:mine, :level, :warning))
    Logger.info("three")
    Logger.error("four")
    logged(2)
    crashes()
    show(:logger.remove_handler(:mine))
    show(:logger.remove_handler(:mine))
    file()
    show(for f <- [:go, :module_info], do: function_exported?(__MODULE__, f, 0))
  end

  defp file do
    path = Path.join(System.tmp_dir!(), "conf_log_#{System.pid()}")
    config = %{file: String.to_charlist(path), max_no_bytes: 1000, max_no_files: 1}
    formatter = Logger.Formatter.new(format: "[$level] $message\n", colors: [enabled: false])
    show(:logger.add_handler(:file, :logger_std_h, %{config: config, formatter: formatter}))
    for i <- 1..120, do: Logger.info("line #{i}")
    show(Logger.flush())
    show(path |> File.read!() |> String.split("\n") |> Enum.take(-2))
    show(File.exists?(path <> ".0"))
    show(:logger.remove_handler(:file))
    for f <- [path, path <> ".0"], do: File.rm(f)
  end

  defp crashes do
    Process.flag(:trap_exit, true)

    for crash <- [
          fn -> raise "raised" end,
          fn -> throw(:thrown) end,
          fn -> :erlang.error(:bad) end,
          fn -> hd([__MODULE__] ++ Process.get()).nope(1) end,
          fn -> hd([__MODULE__.None] ++ Process.get()).nope() end
        ] do
      spawn(crash)
      logged(1)
    end

    # An exit of a plain process logs nothing.
    spawn(fn -> exit(:quiet) end)
    crash_server(:crash)
    crash_server(:other)
    crash_server({:match, 3})
    Task.start(fn -> raise "in the task" end)
    logged(1)

    # Logger drops the reports of `proc_lib` and of the supervisor.
    :proc_lib.spawn(fn -> exit(:not_quiet) end)
    {:ok, sup} = Supervisor.start_link([{Server, :conf_log_child}], strategy: :one_for_one)
    send(:conf_log_child, :crash)
    logged(1)
    Supervisor.stop(sup)
  end

  # The next server can take the name only after the end of this one.
  defp crash_server(message) do
    {:ok, pid} = Server.start_link(:conf_log_server)
    send(pid, message)
    logged(1)
    receive(do: ({:EXIT, ^pid, _} -> :ok))
  end

  defp logged(0), do: :ok

  defp logged(n) do
    receive do
      {:logged, level, text, meta} -> IO.inspect({level, text, meta})
    end

    logged(n - 1)
  end

  defp show(value), do: IO.inspect(value)
end
