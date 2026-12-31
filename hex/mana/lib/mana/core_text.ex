defmodule Mana.CoreText do
  @moduledoc """
  This module prints Core Erlang in the grammar of `erlc +to_core`, for
  `manac`.

  `:core_pp` indents each element of a list or tuple by the width of the
  elements before it. A long literal is then quadratic in time and in size. This
  printer writes lists flat and writes no indentation. It writes only the
  annotations that `manac` reads: the name of a fun, and the `md5` and the `funs`
  that `Mana.CoreDump` adds to the module.
  """

  @doc "Returns the text of a node as iodata of Unicode characters."
  def format(node), do: node(:cerl.type(node), node)

  defp node(:literal, n), do: literal(:cerl.concrete(n))
  defp node(:var, n), do: var(:cerl.var_name(n))
  defp node(:values, n), do: values(:cerl.values_es(n))
  defp node(:tuple, n), do: [?{, commas(:cerl.tuple_es(n)), ?}]
  defp node(:cons, n), do: [?[, format(:cerl.cons_hd(n)), cons_tail(:cerl.cons_tl(n))]

  defp node(:binary, n) do
    ["\#{", join(:cerl.binary_segments(n), &segment/1), "}#"]
  end

  defp node(:map, n) do
    arg = :cerl.map_arg(n)
    empty? = :cerl.type(arg) == :literal and :cerl.concrete(arg) == %{}
    ["~{", commas(:cerl.map_es(n)), if(empty?, do: [], else: [?|, format(arg)]), "}~"]
  end

  defp node(:map_pair, n) do
    arrow =
      case :cerl.concrete(:cerl.map_pair_op(n)) do
        :assoc -> "=>"
        :exact -> ":="
      end

    [format(:cerl.map_pair_key(n)), arrow, format(:cerl.map_pair_val(n))]
  end

  defp node(:alias, n), do: [format(:cerl.alias_var(n)), " = ", format(:cerl.alias_pat(n))]

  defp node(:let, n) do
    [
      "let ",
      values(:cerl.let_vars(n)),
      " = ",
      format(:cerl.let_arg(n)),
      "\nin ",
      format(:cerl.let_body(n))
    ]
  end

  defp node(:letrec, n) do
    ["letrec\n", defs(:cerl.letrec_defs(n)), "in ", format(:cerl.letrec_body(n))]
  end

  defp node(:seq, n), do: ["do ", format(:cerl.seq_arg(n)), "\n", format(:cerl.seq_body(n))]

  defp node(:case, n) do
    ["case ", format(:cerl.case_arg(n)), " of\n", clauses(:cerl.case_clauses(n)), "end"]
  end

  defp node(:receive, n) do
    [
      ["receive\n", clauses(:cerl.receive_clauses(n))],
      ["after ", format(:cerl.receive_timeout(n)), " -> ", format(:cerl.receive_action(n))]
    ]
  end

  defp node(:fun, n) do
    text = ["fun (", commas(:cerl.fun_vars(n)), ") ->\n", format(:cerl.fun_body(n))]
    annotated(text, Enum.filter(:cerl.get_ann(n), &match?({:id, _}, &1)))
  end

  defp node(:apply, n), do: ["apply ", format(:cerl.apply_op(n)), args(:cerl.apply_args(n))]

  defp node(:call, n) do
    [
      "call ",
      format(:cerl.call_module(n)),
      ?:,
      format(:cerl.call_name(n)),
      args(:cerl.call_args(n))
    ]
  end

  defp node(:primop, n), do: ["primop ", format(:cerl.primop_name(n)), args(:cerl.primop_args(n))]
  defp node(:catch, n), do: ["catch ", format(:cerl.catch_body(n))]

  defp node(:try, n) do
    [
      ["try ", format(:cerl.try_arg(n))],
      ["\nof ", values(:cerl.try_vars(n)), " -> ", format(:cerl.try_body(n))],
      ["\ncatch ", values(:cerl.try_evars(n)), " -> ", format(:cerl.try_handler(n))]
    ]
  end

  defp node(:module, n) do
    facts = for {key, _} = fact <- :cerl.get_ann(n), key in [:md5, :funs], do: fact

    text = [
      ["module ", format(:cerl.module_name(n)), " [", commas(:cerl.module_exports(n)), "]\n"],
      ["attributes [", join(:cerl.module_attrs(n), &definition/1), "]\n"],
      [defs(:cerl.module_defs(n)), "end"]
    ]

    [annotated(text, facts), "\n"]
  end

  defp node(type, _n), do: raise(ArgumentError, "unsupported Core Erlang node: #{type}")

  defp literal(v) when is_integer(v), do: Integer.to_string(v)
  defp literal(v) when is_float(v), do: :erlang.float_to_binary(v)
  defp literal(v) when is_atom(v), do: atom(v)
  defp literal([]), do: "[]"
  defp literal([head | tail]), do: [?[, literal(head), literal_tail(tail)]
  defp literal(v) when is_tuple(v), do: [?{, join(Tuple.to_list(v), &literal/1), ?}]
  defp literal(v) when is_bitstring(v), do: ["\#{", literal_segments(v), "}#"]

  defp literal(v) when is_map(v) do
    ["~{", join(Map.to_list(v), fn {k, x} -> [literal(k), "=>", literal(x)] end), "}~"]
  end

  defp literal(v) when is_function(v) do
    [module: m, name: f, arity: a] = Enum.map([:module, :name, :arity], &Function.info(v, &1))
    ["fun ", atom(m), ?:, atom(f), ?/, Integer.to_string(a)]
  end

  defp annotated(text, []), do: text
  defp annotated(text, facts), do: ["( ", text, "\n-| ", literal(facts), " )"]

  defp literal_tail([]), do: "]"
  defp literal_tail([head | tail]), do: [?,, literal(head) | literal_tail(tail)]
  defp literal_tail(tail), do: [?|, literal(tail), ?]]

  defp literal_segments(<<byte, rest::bitstring>>) when rest != <<>> do
    [literal_segment(byte, 8), ?, | literal_segments(rest)]
  end

  defp literal_segments(<<>>), do: []

  defp literal_segments(last) do
    size = bit_size(last)
    <<value>> = <<0::size(8 - size), last::bitstring>>
    [literal_segment(value, size)]
  end

  defp literal_segment(value, size) do
    spec = ">(#{size},1,'integer',['unsigned','big'])"
    ["#<", Integer.to_string(value), spec]
  end

  defp cons_tail(n) do
    case :cerl.type(n) do
      :cons -> [?,, format(:cerl.cons_hd(n)) | cons_tail(:cerl.cons_tl(n))]
      :literal -> literal_tail(:cerl.concrete(n))
      _ -> [?|, format(n), ?]]
    end
  end

  defp segment(n) do
    spec = [
      :cerl.bitstr_size(n),
      :cerl.bitstr_unit(n),
      :cerl.bitstr_type(n),
      :cerl.bitstr_flags(n)
    ]

    ["#<", format(:cerl.bitstr_val(n)), ">(", commas(spec), ?)]
  end

  defp clauses(cs) do
    for c <- cs do
      [
        [values(:cerl.clause_pats(c)), " when ", format(:cerl.clause_guard(c))],
        [" ->\n", format(:cerl.clause_body(c)), "\n"]
      ]
    end
  end

  defp defs(ds), do: Enum.map(ds, &[definition(&1), "\n"])
  defp definition({name, value}), do: [format(name), " = ", format(value)]

  defp values(ns), do: [?<, commas(ns), ?>]
  defp args(ns), do: [" (", commas(ns), ?)]
  defp commas(ns), do: join(ns, &format/1)
  defp join(items, fun), do: Enum.map_intersperse(items, ?,, fun)

  # Two names never give the same text. These are the rules of `:core_pp`.
  defp var({name, arity}), do: [atom(name), ?/, Integer.to_string(arity)]
  defp var(name) when is_integer(name), do: [?_, Integer.to_string(name)]

  defp var(name) do
    case Atom.to_string(name) do
      <<c, _::binary>> = s when c in ?A..?Z -> s
      "_" <> _ = s -> ["_X", s]
      s -> [?_, s]
    end
  end

  defp atom(a), do: :io_lib.write_string(Atom.to_charlist(a), ?')
end
