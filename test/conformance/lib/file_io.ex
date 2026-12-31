defmodule Conf.File do
  @moduledoc """
  Real filesystem I/O through the Elixir File module and :file directly.
  The program runs inside a scratch dir that it creates. Every printed
  value is deterministic: list_dir output is sorted, and stat prints as
  size and type only.
  """

  @dir "/tmp/mana_conf_file_scratch"

  def go do
    File.rm_rf!(@dir)
    File.mkdir_p!(@dir)

    # whole-file round trip
    p = Path.join(@dir, "a.txt")
    IO.puts(inspect(File.write(p, "hello mana\n")))
    IO.puts(inspect(File.read(p)))
    IO.puts(inspect(File.read!(p) == "hello mana\n"))

    # append with write_file/3
    IO.puts(inspect(:file.write_file(p, "more\n", [:append])))
    IO.puts(inspect(File.read!(p)))

    # missing file errors
    IO.puts(inspect(File.read(Path.join(@dir, "nope"))))
    IO.puts(inspect(:file.delete(Path.join(@dir, "nope"))))

    # exists?, dir?, and stat
    IO.puts(inspect(File.exists?(p)))
    IO.puts(inspect(File.dir?(@dir)))
    IO.puts(inspect(File.exists?(Path.join(@dir, "nope"))))
    {:ok, st} = File.stat(p)
    IO.puts(inspect({st.size, st.type, st.access}))
    {:ok, raw} = :file.read_file_info(String.to_charlist(p), [{:time, :posix}])
    IO.puts(inspect(elem(raw, 0)))
    IO.puts(inspect(elem(raw, 1)))
    IO.puts(inspect(is_integer(elem(raw, 4))))

    # Dirs and listing. The listing is sorted because readdir order depends on the fs.
    File.mkdir!(Path.join(@dir, "sub"))
    File.write!(Path.join(@dir, "b.txt"), "b")
    File.write!(Path.join([@dir, "sub", "c.txt"]), "c")
    IO.puts(inspect(Enum.sort(File.ls!(@dir))))
    IO.puts(inspect(Enum.sort(File.ls!(Path.join(@dir, "sub")))))
    IO.puts(inspect(File.ls(Path.join(@dir, "nope"))))

    # rename and copy
    IO.puts(inspect(File.rename(Path.join(@dir, "b.txt"), Path.join(@dir, "b2.txt"))))
    IO.puts(inspect(File.exists?(Path.join(@dir, "b.txt"))))
    IO.puts(inspect(:file.copy(p, Path.join(@dir, "a2.txt"))))
    IO.puts(inspect(File.read!(Path.join(@dir, "a2.txt")) == File.read!(p)))

    # handle-based :file: open, read, position, write, close
    {:ok, fd} = :file.open(String.to_charlist(p), [:read, :binary])
    IO.puts(inspect(:file.read(fd, 5)))
    IO.puts(inspect(:file.position(fd, 0)))
    IO.puts(inspect(:file.read(fd, 5)))
    IO.puts(inspect(:file.position(fd, {:eof, 0}) |> elem(0)))
    IO.puts(inspect(:file.read(fd, 1)))
    IO.puts(inspect(:file.close(fd)))

    {:ok, fd2} = :file.open(String.to_charlist(Path.join(@dir, "w.bin")), [:write, :binary])
    IO.puts(inspect(:file.write(fd2, ["ab", ?c, <<"d">>])))
    IO.puts(inspect(:file.close(fd2)))
    IO.puts(inspect(File.read!(Path.join(@dir, "w.bin"))))

    # exclusive create
    IO.puts(inspect(elem(:file.open(String.to_charlist(p), [:write, :exclusive]), 0)))

    # A symlink is itself for lstat, and rm_rf removes it but not its target.
    keep = @dir <> "_keep"
    File.rm_rf!(keep)
    File.mkdir_p!(keep)
    File.write!(Path.join(keep, "precious"), "x")
    link = Path.join(@dir, "link")
    :ok = File.ln_s(keep, link)
    IO.inspect({File.lstat!(link).type, File.stat!(link).type})
    IO.inspect(elem(:file.read_link_info(String.to_charlist(link)), 1) |> elem(2))
    IO.inspect(File.rm_rf!(link))
    IO.inspect({File.ls!(keep), File.exists?(link)})
    File.rm_rf!(keep)

    # cleanup
    IO.puts(inspect(File.rm(Path.join(@dir, "a2.txt"))))
    IO.puts(inspect(File.rmdir(Path.join(@dir, "sub"))))
    File.rm_rf!(@dir)
    IO.puts(inspect(File.exists?(@dir)))

    :ok
  end
end
