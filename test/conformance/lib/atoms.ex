defmodule Conf.Atoms do
  @moduledoc """
  Atoms outside ASCII: conversions with each encoding, and how display and
  io_lib print them.
  """

  def go do
    :erlang.display(:erlang.atom_to_binary(:é, :latin1))
    :erlang.display(:erlang.atom_to_binary(:é, :utf8))
    :erlang.display(:erlang.atom_to_binary(:日本))
    :erlang.display(:erlang.atom_to_list(:日本))
    :erlang.display(:erlang.binary_to_atom(<<233>>, :latin1) == :é)
    :erlang.display(:erlang.binary_to_existing_atom("é") == :é)
    :erlang.display(:erlang.list_to_atom([233]) == :é)
    :erlang.display(bad(fn -> :erlang.atom_to_binary(:日本, :latin1) end))
    :erlang.display(bad(fn -> :erlang.binary_to_atom(<<233>>) end))
    :erlang.display(bad(fn -> :erlang.atom_to_binary(:a, :foo) end))

    for a <- [:é, :aé, :Éa, :日本, :"a b", :"it's\\n\n", :"a\tb\e\0", :Foo, :else, :of, :maybe, :"", :_a, :a?, :a@b],
        do: :erlang.display(a)

    for l <- [~c"a\n", ~c"a\tb\r", ~c"\e", ~c"a\b", [127], ~c"a\"b\\", [255, 256], [0, 65]],
        do: :erlang.display(l)

    IO.puts(Atom.to_string(:日本))
    :ok
  end

  defp bad(f) do
    f.()
  rescue
    ArgumentError -> :badarg
  end
end
