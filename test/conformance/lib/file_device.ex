defmodule Conf.FileDevice do
  @moduledoc """
  Open files through the :file, IO and IO.stream APIs, the file functions that
  take a mode or change metadata, and their errors.
  """
  @dir "/tmp/mana_conf_file_device"

  def go do
    File.rm_rf!(@dir)
    File.mkdir_p!(@dir)
    io_device()
    utf8()
    lines()
    position()
    modes()
    raw()
    streams()
    metadata()
    links_and_copies()
    errors()
    owner_death()
    standard_device()
    IO.inspect(File.rm_rf!(@dir) |> length())
  end

  defp path(name), do: Path.join(@dir, name)

  defp io_device do
    p = path("io.txt")
    h = File.open!(p, [:write])
    IO.inspect({is_pid(h), IO.write(h, "one"), IO.puts(h, " two"), IO.binwrite(h, "three\nfour")})
    IO.inspect({:io.format(h, "~p~n", [{:a, 1}]), :file.write(h, ["x", ?y]), File.close(h)})
    IO.inspect(File.read!(p))

    h = File.open!(p)
    IO.inspect({IO.gets(h, "prompt"), IO.read(h, 3), IO.read(h, :line), IO.binread(h, 2)})
    IO.inspect({IO.binread(h, :line), IO.read(h, :eof), IO.read(h, :line), IO.binread(h, 1)})
    IO.inspect({catch_error(fn -> IO.write(h, "x") end), File.close(h), File.close(h)})
    IO.inspect(catch_error(fn -> IO.read(h, :line) end))

    IO.inspect(File.open(p, [:read], fn h -> IO.read(h, :line) end))
    h = File.open!(p, [:read, :charlist])
    IO.inspect({IO.read(h, :line), :file.read(h, 2), File.close(h)})

    h = File.open!(path("add.txt"), [:append])
    IO.write(h, "a")
    File.close(h)
    h = File.open!(path("add.txt"), [:append])
    IO.write(h, "b")
    File.close(h)
    IO.inspect(File.read!(path("add.txt")))
  end

  defp catch_error(f) do
    f.()
  rescue
    e -> e.__struct__
  end

  defp utf8 do
    p = path("utf8.txt")
    h = File.open!(p, [:write, :utf8])
    IO.inspect({IO.write(h, "jalapeño\n"), IO.puts(h, "日本"), File.close(h)})
    IO.inspect(File.read!(p))
    h = File.open!(p, [:read, :utf8])
    IO.inspect({IO.read(h, 7), IO.read(h, :line), IO.getn(h, "", 1), IO.read(h, :eof)})
    File.close(h)
    h = File.open!(p, [:read])
    IO.inspect({IO.read(h, :line), IO.binread(h, :eof)})
    File.close(h)
    h = File.open!(path("latin1.txt"), [:write])
    IO.inspect(catch_error(fn -> IO.write(h, "日") end))
    File.close(h)
    IO.inspect(File.read!(path("latin1.txt")))
  end

  defp lines do
    p = path("lines.txt")
    long = String.duplicate("z", 70_000)
    File.write!(p, "a\r\nb\n\n" <> long <> "\nlast")

    for modes <- [[:read], [:read, :raw], [:read, :raw, :read_ahead], [:read, {:read_ahead, 7}]] do
      h = File.open!(p, modes)
      sizes = Stream.repeatedly(fn -> :file.read_line(h) end) |> Enum.take_while(&(&1 != :eof))
      IO.inspect(Enum.map(sizes, fn {:ok, l} -> {byte_size(l), String.slice(l, 0, 3)} end))
      File.close(h)
    end
  end

  defp position do
    p = path("pos.txt")

    for extra <- [[], [:raw], [:raw, {:read_ahead, 4}]] do
      File.write!(p, "0123456789")
      {:ok, h} = :file.open(p, [:read, :write, :binary | extra])
      IO.inspect({:file.read(h, 3), :file.position(h, :cur), :file.position(h, {:cur, -1})})
      IO.inspect({:file.read(h, 2), :file.write(h, "AB"), :file.read(h, 2)})
      IO.inspect({:file.pread(h, 1, 3), :file.pread(h, [{0, 1}, {8, 9}, {20, 1}])})
      IO.inspect({:file.pwrite(h, 9, "zz"), :file.pwrite(h, [{0, "x"}, {1, ["y"]}])})
      IO.inspect({:file.position(h, {:eof, -2}), :file.read(h, 10), :file.read(h, 1)})
      IO.inspect({:file.position(h, 4), :file.truncate(h), :file.sync(h), :file.datasync(h)})
      IO.inspect({:file.position(h, -1), :file.position(h, {:bof, 1}), :file.position(h, :foo)})
      IO.inspect({:file.close(h), File.read!(p)})
    end
  end

  defp modes do
    p = path("modes.txt")
    IO.inspect({File.write(p, "x", [:exclusive]), File.write(p, "y", [:exclusive]), File.read!(p)})
    IO.inspect({File.write(p, "z", [:append]), File.write(p, [?w, "v"], [:append, :raw])})
    IO.inspect(File.read!(p))
    IO.inspect({File.write(p, "é", [:utf8]), File.read!(p)})
    IO.inspect({File.write(p, "short", [:write, :read]), File.read!(p)})
    IO.inspect({File.open(p, [:exclusive]), File.open(p, [:read, :nonsense]) |> elem(0)})
    IO.inspect(File.open(@dir, [:read]))
    {:ok, h} = File.open("/dev/null", [:write])
    IO.inspect({IO.write(h, "gone"), File.close(h)})
    {:ok, h} = File.open(p, [:write, :delayed_write])
    IO.inspect({:file.write(h, "de"), :file.write(h, "layed"), File.close(h), File.read!(p)})
  end

  defp raw do
    p = path("raw.txt")
    {:ok, h} = :file.open(p, [:write, :raw])
    IO.inspect({:file.write(h, "raw\n"), :file.read(h, 1), :file.close(h), :file.close(h)})
    {:ok, h} = :file.open(p, [:read, :raw])
    IO.inspect({:file.read(h, 2), :file.write(h, "no"), :file.write(h, :bad)})
    me = self()
    spawn_link(fn -> send(me, {:other, not_owner(h)}) end)
    receive do: ({:other, r} -> IO.inspect(r))
    IO.inspect({:file.read(h, 9), :file.read(h, 9), :file.close(h), :file.read(h, 1)})
  end

  defp not_owner(h) do
    :file.read(h, 1)
  rescue
    e -> e
  end

  defp streams do
    p = path("stream.txt")
    IO.inspect(File.write!(p, "l1\nl2\r\nl3"))
    IO.inspect(File.stream!(p) |> Enum.to_list())
    IO.inspect(File.stream!(p, 4) |> Enum.to_list())
    IO.inspect(File.stream!(p, [], :line) |> Enum.take(1))
    IO.inspect(File.stream!(p, [:utf8]) |> Enum.map(&String.trim/1))
    IO.inspect(File.stream!(p) |> Enum.count())
    q = path("copy.txt")
    File.stream!(p) |> Stream.map(&String.upcase/1) |> Stream.into(File.stream!(q)) |> Stream.run()
    IO.inspect(File.read!(q))
    h = File.open!(q)
    IO.inspect(IO.stream(h, :line) |> Enum.to_list())
    File.close(h)
    h = File.open!(q)
    IO.inspect(IO.binstream(h, 5) |> Enum.to_list())
    File.close(h)
    h = File.open!(q, [:write])
    IO.inspect(Enum.into(["a", "b"], IO.stream(h, :line)) == IO.stream(h, :line))
    File.close(h)
    IO.inspect(File.read!(q))
    IO.inspect(try do File.stream!(path("none")) |> Enum.to_list() rescue e -> Exception.message(e) end)
  end

  defp metadata do
    p = path("meta.txt")
    IO.inspect(File.touch(p))
    IO.inspect(File.touch(p, 1_000_000_000))
    IO.inspect(File.stat!(p).mtime)
    IO.inspect(File.stat!(p, time: :posix).mtime)
    IO.inspect(File.stat!(p, time: :local).mtime == :calendar.universal_time_to_local_time({{2001, 9, 9}, {1, 46, 40}}))
    IO.inspect(File.touch(p, {{2020, 2, 29}, {12, 30, 1}}))
    IO.inspect(File.stat!(p).mtime)
    IO.inspect({File.chmod(p, 0o640), Bitwise.band(File.stat!(p).mode, 0o7777)})
    IO.inspect({File.stat!(p).mode, File.stat!(p).links, File.stat!(p).size})
    IO.inspect({File.chmod(p, 0o444), File.stat!(p).access})
    stat = File.stat!(p)
    IO.inspect(File.write_stat(p, %{stat | mode: 0o600, mtime: {{2010, 1, 2}, {3, 4, 5}}}))
    IO.inspect({File.stat!(p).mtime, File.stat!(p).access})
    IO.inspect(File.chgrp(p, stat.gid))
    {:ok, h} = :file.open(p, [:read])
    {:ok, info} = :file.read_file_info(h)
    IO.inspect({elem(info, 1), elem(info, 2), elem(info, 3)})
    :file.close(h)
    IO.inspect({File.stat!(@dir).type, File.stat!("/dev/null").type})
  end

  defp links_and_copies do
    cwd = File.cwd!()
    IO.inspect({File.cd(@dir), Path.basename(File.cwd!())})
    File.write!("src", "content")
    File.chmod!("src", 0o755)
    IO.inspect({File.ln("src", "hard"), File.ln_s("src", "soft"), File.read_link("soft")})
    IO.inspect({File.read_link("src"), File.stat!("src").links, File.lstat!("soft").type})
    IO.inspect({File.cp("src", "dst"), File.read!("dst"), Bitwise.band(File.stat!("dst").mode, 0o777)})
    IO.inspect({File.copy("src", "part", 3), File.read!("part")})
    IO.inspect({:file.copy("src", {"part", [:append]}), File.read!("part")})
    File.mkdir_p!("tree/sub")
    File.write!("tree/sub/leaf", "l")
    File.ln_s!("leaf", "tree/sub/link")
    IO.inspect({File.cp_r("tree", "tree2") |> elem(1) |> Enum.sort(), File.read_link("tree2/sub/link")})
    IO.inspect(File.cp("none", "dst"))
    IO.inspect(File.cd!("tree", fn -> File.ls!() end))
    IO.inspect({File.cd("none"), File.cd!(cwd), File.cwd!() == cwd})
    IO.inspect(Path.wildcard(path("tree/**/*")) |> Enum.map(&Path.relative_to(&1, @dir)))
  end

  defp errors do
    for f <- [
          fn -> File.read!(path("none")) end,
          fn -> File.write!(path("none/x"), "") end,
          fn -> File.open!(path("none")) end,
          fn -> File.mkdir!(@dir) end,
          fn -> File.rmdir!(path("none")) end,
          fn -> File.cp!(path("none"), path("x")) end,
          fn -> File.rename!(path("none"), path("x")) end,
          fn -> File.ls!(path("none")) end,
          fn -> File.stat!(path("none")) end,
          fn -> File.touch!(path("none/x")) end
        ] do
      IO.puts(try do f.() rescue e -> Exception.message(e) end)
    end

    IO.inspect(for r <- [:enoent, :eacces, :enotdir, :badarg, :terminated, :what], do: :file.format_error(r))
    IO.inspect({File.read("a\0b"), :file.read_file(12), :file.write_file(@dir, "x"), :file.list_dir(1)})
    IO.inspect({File.rmdir(path("tree")), File.rm(@dir) |> elem(0), File.read(@dir)})
  end

  defp owner_death do
    me = self()

    {pid, ref} =
      spawn_monitor(fn ->
        send(me, {:handle, File.open!(path("owned.txt"), [:write])})
      end)

    h = receive do: ({:handle, h} -> h)
    receive do: ({:DOWN, ^ref, _, ^pid, _} -> :ok)
    ref = Process.monitor(h)
    receive do: ({:DOWN, ^ref, _, _, _} -> :ok)
    IO.inspect(:file.write(h, "x"))
    IO.inspect(:file.read_line(:no_such_device))
  end

  defp standard_device do
    IO.inspect(IO.binwrite("bytes\n"))
    IO.inspect(IO.binwrite(:stdio, ["a", [?b], "\n"]))
    IO.binwrite(<<233, ?\n>>)
    IO.binwrite("é\n")
    IO.inspect(:file.write(:standard_io, "file\n"))
    IO.inspect(:file.write(:standard_io, :bad))
    device = Process.get(:none, :standard_io)
    IO.inspect(:file.write(device, "dynamic\n"))
    IO.inspect(apply(:file, :write, [device, "applied\n"]))
  end
end
