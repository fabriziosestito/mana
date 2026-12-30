defmodule Conf.RamFile do
  @moduledoc "Files in memory: the driver ram_file_drv, :file, File, and :erl_tar."

  @dir Path.join(System.tmp_dir!(), "mana_ram_file")

  def go do
    for options <- [[], [:binary]], mode <- 1..3, do: commands(options, mode)
    unopened()
    file()
    tar()
  end

  defp commands(options, mode) do
    port = :erlang.open_port({:spawn, ~c"ram_file_drv"}, options)

    commands = [
      <<1, mode::32, "hello world">>,
      <<2, 5::32>>,
      <<2, 0::32>>,
      <<37>>,
      <<3, -3::32, 2::32>>,
      <<2, 50::32>>,
      <<2, 50::32>>,
      <<3, -3::32, 0::32>>,
      <<3, 1::32, 9::32>>,
      <<3, 20::32, 0::32>>,
      <<2, 1::32>>,
      <<4, "abc">>,
      <<30>>,
      <<17, 2::32, 4::32>>,
      <<17, -1::32, 4::32>>,
      <<17, 100::32, 4::32>>,
      <<17, 1::32, -4::32>>,
      <<2, -1::32>>,
      <<18, 1::32, "ZZ">>,
      <<18, -1::32, "ZZ">>,
      <<18, 30::32, "Q">>,
      <<3, 4::32, 0::32>>,
      <<14>>,
      <<30>>,
      <<3, 9::32, 0::32>>,
      <<14>>,
      <<30>>,
      <<9>>,
      <<19>>,
      <<38, 0::64, 0::64, 0::32>>,
      <<39, 0::64, 100::64>>,
      <<37>>
    ]

    IO.inspect(Enum.map(commands, &command(port, &1)), limit: :infinity, charlists: :as_lists)
    IO.inspect(for item <- [:name, :input, :output, :os_pid], do: Port.info(port, item))
    true = Port.close(port)
  end

  defp unopened do
    port = Port.open({:spawn, "ram_file_drv x"}, [])

    commands = [
      <<2, 4::32>>,
      <<4, 1>>,
      <<9>>,
      <<14>>,
      <<30>>,
      <<37>>,
      <<3, 0::32, 0::32>>,
      <<99>>
    ]

    IO.inspect(Enum.map(commands, &command(port, &1)), charlists: :as_lists)
    Port.close(port)
  end

  defp command(port, command) do
    true = Port.command(port, command)

    receive do
      {^port, {:data, data}} -> data
    after
      0 -> :none
    end
  end

  defp file do
    {:ok, f} = File.open("one\ntwo\nthree", [:ram, :read, :binary])
    IO.inspect(:file.read(f, 5))
    IO.inspect(:file.position(f, {:eof, -5}))
    IO.inspect(:file.read(f, 50))
    IO.inspect(:file.read(f, 1))
    IO.inspect(:file.pread(f, 4, 3))
    IO.inspect(:file.pread(f, [{0, 3}, {100, 1}]))
    IO.inspect(:file.write(f, "x"))
    IO.inspect(File.close(f))
    IO.inspect(:file.read(f, 1))

    {:ok, f} = :file.open(~c"abc", [:ram, :read, :write])
    IO.inspect(:file.position(f, :eof))
    IO.inspect(:file.write(f, ["def", ?g]))
    IO.inspect(:file.pwrite(f, 1, "XY"))
    IO.inspect(:file.pwrite(f, [{10, "end"}]))
    IO.inspect(:ram_file.get_size(f))
    IO.inspect(:ram_file.get_file(f))
    IO.inspect({:file.position(f, 3), :file.truncate(f), :file.sync(f), :file.datasync(f)})
    IO.inspect({:file.position(f, :bof), :file.read(f, 10)})
    IO.inspect({:file.position(f, -1), :file.advise(f, 0, 0, :normal), :file.allocate(f, 0, 10)})
    {:ok, g} = :file.open(~c"", [:ram, :read, :write])
    :file.position(f, 0)
    IO.inspect({:file.copy(f, g), :ram_file.get_file(g)})
    :ok = :file.close(f)
    :ok = :file.close(g)
    IO.inspect(:file.open(~c"abc", [:ram, :append]))

    # The file belongs to its process.
    me = self()
    {pid, ref} = spawn_monitor(fn -> send(me, {:file, File.open("mine", [:ram, :read])}) end)
    assert_down(pid, ref)

    receive do
      {:file, {:ok, f}} -> IO.inspect(:file.read(f, 1))
    end

    big = :binary.copy("0123456789", 50_000)
    {:ok, f} = File.open(big, [:ram, :read, :binary])
    IO.inspect({:erlang.md5(big) == :erlang.md5(read_all(f, [])), File.close(f)})
  end

  defp assert_down(pid, ref) do
    receive do
      {:DOWN, ^ref, _, ^pid, reason} -> IO.inspect(reason)
    end
  end

  defp read_all(f, acc) do
    case :file.read(f, 7000) do
      {:ok, data} -> read_all(f, [acc, data])
      :eof -> acc
    end
  end

  defp tar do
    dir = "#{@dir}_#{System.pid()}"
    File.mkdir_p!(dir)
    path = Path.join(dir, "a.tar")
    long = :binary.copy("long ", 3000)
    files = [{~c"a.txt", "text of a"}, {~c"d/b.bin", <<0, 255, 1>>}, {~c"d/long", long}]
    :ok = :erl_tar.create(path, files)
    tar = File.read!(path)
    File.rm_rf!(dir)

    IO.inspect(:erl_tar.table({:binary, tar}))
    {:ok, out} = :erl_tar.extract({:binary, tar}, [:memory])
    IO.inspect(out == files)
    IO.inspect(:erl_tar.extract({:binary, tar}, [:memory, files: [~c"a.txt"]]))
    IO.inspect(:erl_tar.extract({:binary, "not a tar"}, [:memory]))
    IO.inspect(:erl_tar.extract({:binary, binary_part(tar, 0, 700)}, [:memory]))
  end
end
