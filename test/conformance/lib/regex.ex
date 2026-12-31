defmodule Conf.Regex do
  @moduledoc """
  Conformance program for Regex and :re. Both sides use PCRE2, but BEAM can
  have a newer release, which reports the position of some compile errors
  differently. This program avoids those errors.
  """

  def go do
    r = ~r/h(a+)llo/
    :erlang.display(Regex.match?(r, "haaallo world"))
    :erlang.display(Regex.match?(r, "hello"))
    :erlang.display(Regex.run(r, "xx haallo yy"))
    :erlang.display(Regex.run(r, "xx haallo yy", return: :index))
    :erlang.display(Regex.run(r, "nope"))

    # flags
    :erlang.display(Regex.match?(~r/HeLLo/i, "hello"))
    :erlang.display(Regex.run(~r/^b.c$/m, "abc\nbxc\n"))
    :erlang.display(Regex.match?(~r/a.c/s, "a\nc"))

    # scan (global)
    :erlang.display(Regex.scan(~r/\d+/, "a1 b22 c333"))
    :erlang.display(Regex.scan(~r/(\w)(\d)/, "a1 b2"))
    :erlang.display(Regex.scan(~r/x/, "none"))

    # replace and split
    :erlang.display(Regex.replace(~r/\d+/, "a1 b22", "N"))
    :erlang.display(Regex.replace(~r/(a)(b)/, "ab ab", "\\2\\1"))
    :erlang.display(Regex.split(~r/,\s*/, "a, b,c"))
    :erlang.display(Regex.split(~r/\d/, "a1b2c", include_captures: true))

    # named captures
    nr = ~r/(?P<year>\d{4})-(?P<month>\d{2})/
    :erlang.display(Regex.names(nr) |> Enum.sort())
    :erlang.display(Regex.named_captures(nr, "on 2024-05 we"))
    :erlang.display(Regex.run(nr, "2024-05", capture: [:month]))

    # anchors and classes (validate_format shapes)
    :erlang.display(Regex.match?(~r/^[a-z0-9._%+-]+@[a-z0-9.-]+$/, "me@example.com"))
    :erlang.display(Regex.match?(~r/^[a-z0-9._%+-]+@[a-z0-9.-]+$/, "not an email"))

    # compile from a string, and the error path
    {:ok, rc} = Regex.compile("^ab+c")
    :erlang.display(Regex.match?(rc, "abbbc"))
    :erlang.display(Regex.compile("(unclosed"))

    # unicode
    :erlang.display(Regex.match?(~r/héllo/u, "well héllo"))
    :erlang.display(Regex.scan(~r/./u, "héo"))

    # options of :re.run, and the errors for bad ones
    for {subject, re, opts} <- [
          {"xabc", "abc", [:anchored]},
          {"abc", "abc", [:anchored, {:capture, :all, :binary}]},
          {"héy", "h(.)y", [:unicode, {:capture, :all, :list}]},
          {"ABC", "b", [:caseless, {:capture, :first, :index}]},
          {"aaa", "a+", [:ungreedy, {:capture, :all, :list}]},
          {"abc", "b", [{:offset, 2}]},
          {"abc", "b", [{:offset, 9}]},
          {"abc", "b", [:no_such_option]},
          {"abc", "b", [{:capture, :all, :no_such_type}]}
        ] do
      show(fn -> :re.run(subject, re, opts) end)
    end

    dollar()
    unmatched_groups()
    bytes_and_unicode()
    syntax()
    global()
    captures()
    compile_options()
    run_options()
    compile_errors()
    handles()
    limits()
    concurrent()

    # a capture list that is young when the matches allocate
    ids = Enum.map([2, 1], &String.to_integer(Integer.to_string(&1)))
    subject = String.duplicate("k1=v1;", 2000)

    ok =
      Enum.all?(1..10, fn _ ->
        ids = Enum.map(ids, &(&1 + 0))
        {:match, all} = :re.run(subject, "(\\w+)=(\\w+)", [:global, {:capture, ids, :binary}])
        length(all) == 2000 and Enum.all?(all, &(&1 == ["v1", "k1"]))
      end)

    :erlang.display(ok)

    # The capture names are fresh terms, and the result is larger than a small nursery.
    names = for n <- [~c"key", ~c"val"], do: :erlang.list_to_binary(n)
    opts = [:global, {:capture, names, :binary}]
    {:match, all} = :re.run(:binary.copy("k1=v2;", 300), "(?<key>k.)=(?<val>v.)", opts)
    :erlang.display({length(all), Enum.uniq(all)})

    # under load (interning and GC)
    :erlang.display(churn(200, 0))
  end

  defp show(fun) do
    result =
      try do
        fun.()
      rescue
        ArgumentError -> :badarg
      end

    :erlang.display(result)
  end

  defp dollar do
    show(fn -> Regex.match?(~r/^\w+$/, "abc\n") end)
    show(fn -> Regex.match?(~r/^\w+$/, "abc\n\n") end)
    show(fn -> :re.run("abc\n", "^\\w+$", [:dollar_endonly]) end)
    show(fn -> :re.run("abc\n", "c\\Z") end)
    show(fn -> :re.run("abc\n", "c\\z") end)
  end

  defp unmatched_groups do
    r = ~r/(\d+)(px)?(em)?/
    show(fn -> Regex.run(r, "12") end)
    show(fn -> Regex.run(r, "12em") end)
    show(fn -> Regex.run(r, "12", capture: :all_but_first) end)
    show(fn -> Regex.scan(r, "1 2px 3em") end)
    show(fn -> Regex.run(r, "12", return: :index, capture: [2, 1, 9]) end)
  end

  defp bytes_and_unicode do
    show(fn -> :re.run("héllo", "\\w+", [{:capture, :all, :binary}]) end)
    show(fn -> :re.run("héllo", "\\w+", [:unicode, {:capture, :all, :binary}]) end)
    show(fn -> :re.run("héllo", "\\w+", [:unicode, :ucp, {:capture, :all, :binary}]) end)
    show(fn -> :re.run(<<233, ?a>>, "a") end)
    show(fn -> :re.run([233, ?a], "a") end)
    show(fn -> :re.run([233, ?a], "a", [:unicode]) end)
    show(fn -> :re.run([8364, ?a], "a") end)
    show(fn -> :re.run([8364, ?a], [8364], [:unicode, {:capture, :all, :list}]) end)
    show(fn -> :re.run(["a", [?b | "c"]], "bc") end)
    show(fn -> :re.run(<<?a, 255>>, "a", [:unicode]) end)
    show(fn -> :re.run("é", ".", [:unicode, {:offset, 1}]) end)
    show(fn -> :re.run("É", "é", [:unicode, :caseless]) end)
    show(fn -> Regex.scan(~r/\p{L}+/u, "日本 x γδ") end)
    show(fn -> :re.run("é", "(*UTF)^.$") end)
    show(fn -> :re.run("é", "(*UTF)^.$", [:never_utf]) end)
  end

  defp syntax do
    for {subject, re, opts} <- [
          {"xa b", "[a b]+", [:extended]},
          {"aaa", "a*+a", []},
          {"&", "[a&&b]", []},
          {"~", "[a~~b]", []},
          {"<a>", "\\<a\\>", []},
          {"a\r\nb", "\\v+", []},
          {"say 'hi' \"x\"", "(['\"]).*?\\1", []},
          {"aabb", "(?<c>\\w)\\k<c>", [{:capture, :all, :binary}]},
          {"price 42", "(?<=price )\\d+", []},
          {"cost 42", "(?<!price )\\b\\d+", []},
          {"foobaz foobar", "foo(?=bar)", []},
          {"foobar foobaz", "foo(?!bar)", []},
          {"f(a(b)c)", "\\((?:[^()]++|(?R))*\\)", []},
          {"foobar", "foo\\Kbar", []},
          {"bd", "^(?:(a)|b)(?(1)c|d)$", []}
        ],
        do: show(fn -> :re.run(subject, re, opts) end)
  end

  defp global do
    for {subject, re, opts} <- [
          {"aa", "a*?", []},
          {"baab", "a*", []},
          {"baab", "|a", []},
          {"héy", "x?", [:unicode]},
          {"héy", "x?", []},
          {"a\r\nb", "x?", [{:newline, :any}]},
          {"a\r\nb\r\n", "^.*$", [:multiline, {:newline, :crlf}]},
          {"abab", "ab", [:anchored]},
          {"ab cd", "\\b", []},
          {"a1b2", "(\\w)(\\d)?", [{:capture, :all_but_first, :list}]},
          {"abc", "z", [{:offset, 9}]},
          {"aXbX", "X", [{:capture, :none}]}
        ],
        do: show(fn -> :re.run(subject, re, [:global | opts]) end)

    show(fn -> Regex.split(~r/\b/, "ab cd") end)
    show(fn -> Regex.replace(~r/x*/, "axb", "-") end)
  end

  defp captures do
    re = "(?<year>\\d+)-(?<month>\\d+)"

    for spec <- [
          :all_names,
          [~c"month"],
          ["month", :year, 0, "nope", 9],
          [[?y | "ear"]],
          [],
          [-1],
          [{}],
          [1 | 2]
        ],
        type <- [:index, :binary, :list],
        opts <- [[], [:global]],
        do: show(fn -> :re.run("2024-05", re, [{:capture, spec, type} | opts]) end)

    dup = "(?<n>a)|(?<n>b)|(?<m>c)"

    for subject <- ["a", "b", "c"], spec <- [:all_names, ["m", "n"]] do
      show(fn -> :re.run(subject, dup, [:dupnames, {:capture, spec, :binary}]) end)
    end
  end

  defp compile_options do
    for {subject, re, opts} <- [
          {"xabc", "abc", [:anchored]},
          {"a\nb", "b", [:firstline]},
          {"ab", "(a)(?<x>b)", [:no_auto_capture]},
          {"aaa", "a+", [:ungreedy]},
          {"aB", "AB", [:caseless]},
          {"a\nb", "a.b", [:dotall]},
          {"abc", "abc", [:no_start_optimize]},
          {"a\rb", "^b", [:multiline, {:newline, :cr}]},
          {"a\r\nb", "^b", [:multiline, {:newline, :crlf}]},
          {"a\nb", "^b", [:multiline, {:newline, :lf}]},
          {<<"a", 0, "b">>, "^b", [:multiline, {:newline, :nul}]},
          {"a\vb", "^b", [:multiline, {:newline, :any}]},
          {"a\rb", "^b", [:multiline, {:newline, :anycrlf}]},
          {"a\rb", "^b", [:multiline, {:newline, :bad}]},
          {"\v", "\\R", [:bsr_anycrlf]},
          {"\v", "\\R", [:bsr_unicode]}
        ],
        do: show(fn -> :re.run(subject, re, opts) end)

    show(fn -> :re.compile("a", [:global]) end)
    show(fn -> :re.compile("a", [:no_such_option]) end)
  end

  defp run_options do
    for {subject, re, opts} <- [
          {"abc", "^a", [:notbol]},
          {"abc", "c$", [:noteol]},
          {"ba", "a*", [:notempty]},
          {"ba", "a*", [:notempty_atstart]},
          {"abab", "^ab", [{:offset, 2}]},
          {"abab", "(?<=a)b", [{:offset, 2}, {:capture, :all, :binary}]},
          {"abc", "(b", [:report_errors]},
          {"abc", "(b", []},
          {"abc", "b", [{:offset, -1}]}
        ],
        do: show(fn -> :re.run(subject, re, opts) end)
  end

  defp compile_errors do
    for re <- [
          "(",
          "[a",
          "a{2,1}",
          "a\\",
          "\\p{Nope}",
          "[[:nope:]]",
          "(?<n>a)(?<n>b)",
          "(?<=a+)b"
        ],
        do: show(fn -> :re.compile(re) end)

    show(fn -> :re.compile(<<255>>, [:unicode]) end)
    show(fn -> Regex.compile("a)", "z") end)
  end

  defp handles do
    {:ok, m} = :re.compile("(?<b>x)(?<a>É)?", [:unicode, :caseless])
    show(fn -> :re.inspect(m, :namelist) end)
    show(fn -> :re.inspect(m, :other) end)
    show(fn -> :re.run("xé", m, [{:capture, :all, :binary}]) end)
    show(fn -> :re.run("xé", m, [:caseless]) end)
    show(fn -> :re.run("xé", m, [{:newline, :cr}]) end)
    show(fn -> {elem(m, 0), elem(m, 1), elem(m, 2), elem(m, 3)} end)

    {:ok, exported} = :re.compile("(?<b>x)(É)?", [:export, :unicode, :caseless])
    imported = :re.import(exported)
    show(fn -> {elem(exported, 0), elem(exported, 2), elem(exported, 3)} end)
    show(fn -> :re.run("xé", imported) end)
    show(fn -> :re.inspect(imported, :namelist) end)
    show(fn -> :re.run("xé", exported) end)
    show(fn -> :re.import(m) end)

    {:ok, r} = Regex.compile("a(b)?", [:export])
    show(fn -> {Regex.run(r, "ab"), Regex.run(Regex.import(r), "a")} end)
  end

  defp limits do
    subject = String.duplicate("a", 40)

    for opts <- [
          [],
          [:report_errors],
          [:global, :report_errors],
          [:report_errors, {:match_limit, 100}],
          [:report_errors, {:match_limit_recursion, 5}]
        ] do
      show(fn -> :re.run(subject, "^(a|aa)+$b", opts) end)
      show(fn -> :re.run(subject <> "!", "^(\\w+)+$", opts) end)
    end

    # The default limit ends this match although a later branch fits.
    show(fn -> :re.run(subject <> "b", "^(?:(a+)+c|a+b)") end)
  end

  # One compiled pattern in use on every scheduler.
  defp concurrent do
    {:ok, m} = :re.compile("(\\w)\\1(\\d+)?")
    parent = self()

    for i <- 1..16 do
      spawn(fn ->
        subject = "abc dd#{i} ee"

        ok =
          Enum.all?(1..300, fn _ ->
            :re.run(subject, m, [:global, {:capture, :all, :binary}]) ==
              {:match, [["dd#{i}", "d", "#{i}"], ["ee", "e"]]}
          end)

        send(parent, {i, ok})
      end)
    end

    :erlang.display(for i <- 1..16, do: receive(do: ({^i, ok} -> ok)))
  end

  defp churn(0, acc), do: acc

  defp churn(n, acc) do
    s = "item#{n} v#{n * 2}"
    [[_, v]] = Regex.scan(~r/v(\d+)/, s)
    churn(n - 1, acc + String.to_integer(v) - n * 2 + if(Regex.match?(~r/item/, s), do: 1, else: 0))
  end
end
