defmodule Conf.IoDevice do
  @moduledoc """
  Output to a device that is a process: StringIO, a registered name, and a
  hand-written server that shows the requests of the I/O protocol.
  """

  def go do
    {:ok, p} = StringIO.open("in\nput")
    show(IO.puts(p, "hidden"))
    show(IO.write(p, ["é", ?x, 0x65E5]))
    show(IO.inspect(p, {:a, [1, 2]}, []))
    show(:io.format(p, "~p ~s~n", [{:x, 1}, "text"]))
    show(:io.fwrite(p, "~w~n", [:w]))
    show(:io.nl(p))
    show(StringIO.contents(p))
    show(IO.read(p, :line))
    show(IO.gets(p, "prompt> "))
    show(IO.gets(p, "prompt> "))
    show(StringIO.flush(p))

    Process.register(p, :conf_device)
    show(IO.puts(:conf_device, "by name"))
    show(StringIO.contents(p))

    server = spawn(&serve/0)
    show(:io.put_chars(server, "a"))
    show(:io.put_chars(server, ["b", ?c]))
    show(:io.format(server, "~p", [1]))
    show(:io.nl(server))
    show(caught(fn -> :io.put_chars(server, "reject") end))
    show(caught(fn -> :io.put_chars(server, "stop") end))
    show(caught(fn -> :io.put_chars(server, "after the end") end))

    show(caught(fn -> :io.put_chars(:nosuch_device, "x") end))
    show(caught(fn -> :io.nl(:nosuch_device) end))
    show(caught(fn -> :io.format(:nosuch_device, "x", []) end))
    show(caught(fn -> :io.put_chars(p, [:not, :text]) end))
    show(caught(fn -> :io.put_chars(self(), "x") end))
    show(caught(fn -> :io.put_chars("a", "x") end))

    for device <- [:standard_io, :user], do: :io.put_chars(device, "std\n")
    IO.puts(:stdio, "to stdio")

    StringIO.close(p)
    # The monitor of the call leaves no message behind.
    :erlang.display(:erlang.process_info(self(), :message_queue_len))
  end

  defp serve do
    receive do
      {:io_request, from, ref, request} ->
        :erlang.display(request)

        case request do
          {:put_chars, _, "stop"} ->
            exit(:stopped)

          {:put_chars, _, "reject"} ->
            send(from, {:io_reply, ref, {:error, :request}})
            serve()

          _ ->
            send(from, {:io_reply, ref, :ok})
            serve()
        end
    end
  end

  defp show(x), do: :erlang.display(x)

  defp caught(f) do
    f.()
  catch
    class, reason -> {class, reason}
  end
end
