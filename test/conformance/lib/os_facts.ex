defmodule Conf.OsFacts do
  @moduledoc "The home directory, the clocks, the host name, and :os.cmd."

  def go do
    home = System.get_env("HOME")
    show(System.user_home() == home)
    show(System.user_home!() == home)
    show(Path.expand("~/x") == Path.join(home, "x"))
    show(Path.expand("~") == home)
    show(:init.get_argument(:home) == {:ok, [[String.to_charlist(home)]]})
    show(:init.get_argument(:no_such_flag))

    for flag <- [:progname, :root] do
      {:ok, [[value]]} = :init.get_argument(flag)
      show(is_list(value) and value != [])
    end

    clocks()
    show(tuple_size(:os.version()))
    {:ok, host} = :inet.gethostname()
    show(host != [] and ?. not in host)

    show(:os.cmd(~c"echo abc"))
    show(:os.cmd(~c"echo abc", %{max_size: 2}))
    show(:os.cmd(~c"echo abc", %{max_size: 100}))
    argparse()
  end

  defp clocks do
    {mega, sec, micro} = :os.timestamp()
    show(abs(mega * 1_000_000 + sec - System.os_time(:second)) <= 1 and micro in 0..999_999)
    show(:calendar.now_to_datetime(:os.timestamp()) |> elem(0) |> elem(0) > 2023)
    a = :os.perf_counter()
    show(:os.perf_counter() >= a)
    show(is_integer(:os.perf_counter(:microsecond)))
    show(:os.perf_counter(1000) >= 0)
  end

  defp argparse do
    command = %{
      arguments: [
        %{name: :verbose, short: ?v, type: :boolean},
        %{name: :level, long: ~c"-level", type: :integer, default: 1},
        %{name: :ratio, long: ~c"-ratio", type: :float},
        %{name: :file}
      ]
    }

    show(parse([~c"-v", ~c"--level", ~c"3", ~c"f.txt"], command))
    show(parse([~c"--ratio", ~c"0.5", ~c"f.txt"], command))
    show(parse([~c"--level", ~c"x", ~c"f.txt"], command))
    show(parse([], command))
  end

  # On BEAM the name of the program is erl.
  defp parse(args, command) do
    case :argparse.parse(args, command, %{progname: ~c"app"}) do
      {:ok, map, path, _command} -> {:ok, map, path}
      {:error, reason} -> IO.puts(:argparse.format_error(reason))
    end
  end

  defp show(x), do: IO.inspect(x, charlists: :as_lists)
end
