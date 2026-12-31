defmodule Conf.Library do
  @moduledoc """
  Functions of OTP and Elixir that the compiler or the runtime once could not
  run: :dict, version 1 of :sets, :re, :uri_string, :inet, normalization, and
  file streams of bytes.
  """

  def go do
    collections()
    addresses()
    uris()
    regexes()
    text()
    streams()
    inflate()
    funs()
    key_errors()
  end

  defp collections do
    d = :dict.from_list(a: 1, b: 2, c: [3])
    d = Enum.reduce(1..40, d, fn n, d -> :dict.store(n, n * n, d) end)
    d = :dict.append(:c, 4, d)
    show(:dict.to_list(d))
    show({:dict.fetch(:a, d), :dict.find(:z, d), :dict.size(d), :dict.is_key(5, d)})
    show(:dict.to_list(:dict.filter(fn k, _ -> is_atom(k) end, d)))
    show(:dict.to_list(:dict.update_counter(:a, 5, d)) |> length())
    show(catching(fn -> :dict.fetch(:zork, d) end))

    s = :sets.from_list(Enum.to_list(1..30) ++ [:a, "b", {1, 2}], version: 1)
    show(:sets.to_list(s))
    show({:sets.is_element(3, s), :sets.is_element(99, s), :sets.size(s)})
    show(:sets.to_list(:sets.union(s, :sets.from_list([:x, 1], version: 1))) |> length())
    show(:sets.to_list(:sets.del_element(1, s)) |> length())

    list = Enum.to_list(1..100)
    taken = Enum.take_random(list, 10)
    show({length(taken), Enum.uniq(taken) == taken, taken -- list})
    show(Enum.take_random([], 3))
    show(length(Enum.take_random(list, 200)))
  end

  defp addresses do
    for a <- ["127.0.0.1", "::1", "fe80::1%lo0", "1:2:3:4:5:6:7:8", "::ffff:1.2.3.4", "127.1", "256.1.1.1", "", "x"] do
      list = String.to_charlist(a)
      show({a, :inet.parse_address(list), :inet.parse_strict_address(list)})
      show({:inet.parse_ipv4_address(list), :inet.parse_ipv6_address(list)})
    end

    show(:inet.ntoa({127, 0, 0, 1}))
    show(:inet.ntoa({0, 0, 0, 0, 0, 0, 0, 1}))
    show(:inet.ipv4_mapped_ipv6_address({1, 2, 3, 4}))
    show({:inet.is_ipv4_address({1, 2, 3, 4}), :inet.is_ip_address({1, 2}), :inet.is_ipv6_address(1)})
  end

  defp uris do
    # The order of the keys of a map can differ.
    for uri <- ["https://u:p@example.com:8080/a/b?x=1&y=%20#frag", ~c"foo://ex/a?q", "//[::1]/x"] do
      show(:uri_string.parse(uri) |> Enum.sort())
    end

    show(:uri_string.parse("ht tp://x"))
    show(:uri_string.normalize("http://EX.com/a/../b/./c"))
    show(:uri_string.recompose(%{scheme: "http", host: "h", path: "/p", query: "q=1"}))
    show(:uri_string.dissect_query("a=1&b=%C3%A9&c"))
    show(:uri_string.compose_query([{"a", "é &"}, {"b", true}]))
    show(:uri_string.resolve("../x", "http://h/a/b/c"))
    show(:uri_string.quote("a b/é"))
  end

  defp regexes do
    show(:re.split("a,b,c", ","))
    show(:re.split("a,b,c", ",", [{:return, :list}, {:parts, 2}]))
    show(:re.split("a1b2c", "([0-9])", [:group, :trim]))
    show(:re.split("aéb", "é", [:unicode, {:return, :list}]))
    show(:re.replace("abc", "b", "[&]", [{:return, :binary}]))
    show(:re.replace("a-b-c", "-", "+", [:global, {:return, :list}]))
    show(:re.replace("a1b22", "([0-9]+)", ~S"<\1>", [:global, {:return, :binary}]))
    swap = fn whole, [a, b] -> [b, "(", whole, ")", a] end
    show(:re.replace("ab-cd", ~S"(\w)(\w)", swap, [:global, {:return, :binary}]))
    show(:re.replace("abc", "x", "y"))
    show(catching(fn -> :re.split("a", id("(")) end))
    show(catching(fn -> :re.replace("a", id("("), "b") end))
    show(catching(fn -> :re.split("a", "b", id([:zork])) end))
  end

  defp text do
    for s <- ["é", "e\u{301}", "\u{FB01}", "한글", "\u{1112}\u{1161}\u{11AB}", "\u{212B}", "a\u{316}\u{301}"],
        form <- [:nfc, :nfd, :nfkc, :nfkd] do
      show({form, s |> String.normalize(form) |> String.to_charlist()})
    end

    show(:unicode.characters_to_nfc_list("e\u{301}"))
    show(:unicode.characters_to_nfd_binary(~c"é") == "e\u{301}")
    show(String.equivalent?("é", "e\u{301}"))
    show(:unicode.bom_to_encoding(<<239, 187, 191, 1>>))
    show(:unicode.bom_to_encoding(<<255, 254, 1>>))
    show(:unicode.encoding_to_bom({:utf16, :little}))
    show({:unicode.bin_is_7bit("a"), :unicode.bin_is_7bit("é")})
  end

  defp streams do
    path = Path.join(System.tmp_dir!(), "mana_conf_library")
    File.write!(path, String.duplicate("x", 23) <> "\né")
    show(Enum.count(File.stream!(path, 5)))
    show(Enum.to_list(File.stream!(path, 5)))
    show(Enum.count(File.stream!(path, 1)))
    show(Enum.count(File.stream!(path)))
    show(Enum.count(File.stream!(path, :line, read_offset: 24)))
    show(Enum.count(File.stream!(path, 5, read_offset: 3)))
    show(catching(fn -> Enum.count(File.stream!(path <> "_none", 5)) end))
    File.rm!(path)
  end

  defp inflate do
    text = Enum.map(1..20_000, &Integer.to_string/1) |> IO.iodata_to_binary()
    z = :zlib.open()
    :ok = :zlib.deflateInit(z)
    data = IO.iodata_to_binary(:zlib.deflate(z, text, :finish))
    :zlib.deflateEnd(z)
    :ok = :zlib.inflateInit(z)
    show(IO.iodata_to_binary(:zlib.inflate(z, data)) == text)
    show(:zlib.inflateEnd(z))
    :ok = :zlib.inflateInit(z)
    half = div(byte_size(data), 2)
    parts = [binary_part(data, 0, half), binary_part(data, half, byte_size(data) - half), ""]
    show(IO.iodata_to_binary(Enum.map(parts, &:zlib.inflate(z, &1))) == text)
    :ok = :zlib.inflateReset(z)
    show(catching(fn -> :zlib.inflate(z, "garbage") end))
    :zlib.close(z)
  end

  # binary_slice/2 passes a function of a letrec as a value.
  defp funs do
    show(Enum.map([0..1, 1..-1//1, 2..9], &binary_slice("héllo", &1)))
    show(:lists.map(fn r -> binary_slice(id("abc"), r) end, [id(0..1), id(-2..-1)]))
  end

  defp key_errors do
    map = id(%{a: 1})

    for f <- [
          fn -> Map.fetch!(map, :b) end,
          fn -> map.b end,
          fn -> %{map | b: 1} end,
          fn -> :maps.get(:b, map) end,
          fn -> :erlang.map_get(:b, map) end,
          fn -> :maps.update(:b, 1, map) end,
          fn -> Map.update!(map, :b, & &1) end,
          fn -> Map.replace!(map, :b, 1) end,
          fn -> Map.get_and_update!(map, :b, &{&1, &1}) end,
          fn -> get_in(map, [Access.key!(:b)]) end,
          fn -> Keyword.fetch!([a: 1], :b) end,
          fn -> struct!(URI, zork: 1) end,
          fn -> id(nil).foo end,
          fn -> :maps.get(:a, id(1)) end,
          fn -> Map.fetch!(%{big: Enum.to_list(1..100), t: {1, "x"}}, :b) end
        ] do
      show(
        try do
          f.()
        rescue
          e in KeyError -> {e.key, e.term, Exception.message(e)}
          e -> {e.__struct__, Exception.message(e)}
        end
      )
    end

    # An error that another one follows keeps its own map.
    show(
      try do
        Map.fetch!(map, :b)
      rescue
        e in KeyError -> {catching(fn -> Map.fetch!(%{c: 1}, :b) end), e.term}
      end
    )
  end

  defp catching(f) do
    f.()
  catch
    class, %struct{} -> {class, struct}
    class, reason -> {class, reason}
  end

  # Keeps the value unknown to the compiler.
  defp id(x), do: :erlang.binary_to_term(:erlang.term_to_binary(x))
  defp show(x), do: IO.inspect(x, charlists: :as_lists, limit: :infinity)
end
