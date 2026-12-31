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

    :erlang.display(:é91 == :"\u{E991}")
    :erlang.display({é91(), apply(__MODULE__, id(:"\u{E991}"), [])})
    IO.puts(Atom.to_string(:日本))
    limits()
    :ok
  end

  def é91, do: 1
  def unquote(:"\u{E991}")(), do: 2

  defp id(x), do: :erlang.binary_to_term(:erlang.term_to_binary(x))

  # 255 characters, not bytes. The limit comes before a bad character after it.
  defp limits do
    long = String.duplicate("a", 256)

    for f <- [
          fn -> :erlang.binary_to_atom(long) end,
          fn -> :erlang.binary_to_atom(long, :latin1) end,
          fn -> :erlang.binary_to_atom(String.duplicate("é", 256)) end,
          fn -> length(:erlang.atom_to_list(:erlang.binary_to_atom(String.duplicate("é", 255)))) end,
          fn -> :erlang.binary_to_atom(long <> <<255>>) end,
          fn -> :erlang.binary_to_atom("a" <> <<255>>) end,
          fn -> :erlang.binary_to_existing_atom(long) end,
          fn -> :erlang.list_to_atom(String.to_charlist(long)) end,
          fn -> :erlang.list_to_atom(String.to_charlist(long) ++ [:x]) end,
          fn -> :erlang.list_to_atom([0x110000]) end,
          fn -> :erlang.list_to_atom([0xD800]) end,
          fn -> :erlang.list_to_atom([?a | :b]) end,
          fn -> :erlang.list_to_existing_atom(String.to_charlist(long)) end,
          fn -> :erlang.binary_to_term(<<131, 118, 256::16, long::binary>>) end,
          fn -> :erlang.binary_to_term(<<131, 119, 1, 255>>) end,
          fn -> :erlang.binary_to_term(<<131, 115, 1, 233>>) == :é end,
          fn -> :erlang.binary_to_term(<<131, 100, 1::16, 233>>) == :é end
        ],
        do: :erlang.display(caught(f))
  end

  defp caught(f) do
    f.()
  catch
    class, reason -> {class, reason}
  end

  defp bad(f) do
    f.()
  rescue
    ArgumentError -> :badarg
  end
end
