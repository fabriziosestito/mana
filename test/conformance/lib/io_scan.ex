defmodule Conf.IoScan do
  @moduledoc """
  The requests that name a function for the device to call: :io.fread and the
  functions that read terms and forms.
  """

  @text """
  12 34.5 foo
  7 x
  {a, [1, 2.5]}.
  foo(X) -> X.
  1 + 2, foo.
  "ab".
  abc
  de\
  """

  def go do
    path = Path.join(System.tmp_dir!(), "mana_conf_io_scan")
    File.write!(path, @text)
    {:ok, file} = :file.open(path, [:read])
    {:ok, binary_file} = File.open(path)
    {:ok, string} = StringIO.open(@text)

    for device <- [file, binary_file, string], do: read(device)
    File.close(file)
    File.close(binary_file)
    show(:file.consult(path))
    File.write!(path, "{a, 1}.\n[b].\n")
    show(:file.consult(path))
    File.rm!(path)
    show(:io_lib.fread(~c"~d ~s", ~c"1 ab c"))
    show(:io_lib.fread(~c"~d", ~c"x"))
  end

  defp read(device) do
    show(:io.fread(device, ~c"", ~c"~d ~f ~a"))
    show(:io.fread(device, ~c"", ~c"~d"))
    show(:io.fread(device, ~c"", ~c"~d"))
    show(:io.get_line(device, ~c""))
    show(:io.read(device, ~c""))
    show(:io.parse_erl_form(device, ~c""))
    show(:io.parse_erl_exprs(device, ~c""))
    show(:io.scan_erl_exprs(device, ~c""))
    show(:io.get_chars(device, ~c"", 1))
    show(:io.get_line(device, ~c""))
    show(:io.get_chars(device, ~c"", 10))
    show(:io.fread(device, ~c"", ~c"~d"))
    show(:io.read(device, ~c""))
  end

  defp show(x), do: IO.inspect(x)
end
