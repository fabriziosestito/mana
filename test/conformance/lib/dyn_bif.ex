defmodule Conf.DynBif do
  @moduledoc """
  Calls of BIFs and of native modules where the module, the function, or the
  argument list is known only at run time.
  """

  def go do
    m = id(:maps)
    io = id(:io)
    ets = id(:ets)
    erl = id(:erlang)

    show(m.keys(%{1 => :a, 2 => :b}))
    show(m.fold(fn k, v, acc -> [{k, v} | acc] end, [], %{1 => :a, 2 => :b}))
    show(m.get(1, %{1 => :a}, 0))
    apply(io, :format, id(["~p ~s~n", [{:x, 1}, "text"]]))
    apply(:io, :format, id(["~p~n", [[1, 2]]]))
    apply(:io, id(:put_chars), ["plain\n"])
    apply(:io, id(:put_chars), [:standard_io, "with a device\n"])
    apply(io, id(:nl), [])

    t = apply(ets, :new, [:conf_dyn_t, [:set, :public, :named_table]])
    show(ets.insert(t, {1, :one}))
    show(apply(:ets, :lookup, id([t, 1])))
    show(is_list(apply(:ets, id(:info), [t])))
    show(apply(ets, id(:delete), [t]))

    for {f, args} <- [
          abs: [-1],
          +: [1, 2],
          "=:=": [1, 1.0],
          element: [2, {:a, :b}],
          tuple_size: [{1, 2, 3}],
          atom_to_binary: [:abc],
          integer_to_list: [255, 16],
          length: [[1, 2, 3]],
          hd: [[]],
          is_atom: [:x],
          node: [],
          error: [:boom],
          exit: [:bye],
          throw: [:ball],
          raise: [:exit, :reason, []],
          apply: [:erlang, :max, [3, 4]],
          float: [10 ** 400]
        ] do
      show(caught(fn -> apply(erl, f, args) end))
    end

    show(apply(erl, id(:self), []) == self())
    show(caught(fn -> apply(erl, id(:no_such_function), [1]) end))
    show(caught(fn -> apply(erl, :abs, [1, 2, 3]) end))
    show(Enum.map([1, -2], &apply(:erlang, id(:abs), [&1])))
    show(apply(id(:math), id(:sqrt), [16]))
    show(apply(id(:unicode), :characters_to_list, ["é"]))
    show(:persistent_term.put(:conf_dyn, 1))
    show(apply(id(:persistent_term), id(:get), [:conf_dyn]))

    pid = self()
    spawn(:erlang, id(:send), [pid, :from_spawn])
    show(receive(do: (x -> x)))
    {_, ref} = :erlang.spawn_opt(:erlang, :exit, id([:gone]), [:monitor])
    show(receive(do: ({:DOWN, ^ref, _, _, reason} -> reason)))

    show(:erlang.function_exported(erl, :no_such_function, 9))
    show(:erlang.make_fun(erl, id(:abs), 1).(-3))
    show(:erlang.make_fun(m, :size, 1).(%{1 => 2}))
    show((&:maps.get/3).(1, %{}, :none))
    (&:io.format/2).("~w~n", [:fun_ref])
    (&:io.put_chars/2).(:standard_io, "fun ref\n")
    package()
    system_modules()
  end

  # The runtime answers these calls without the process behind the module.
  defp system_modules do
    logger = id(:logger)
    show(logger.set_process_metadata(%{a: 1}))
    show(apply(logger, id(:unset_process_metadata), []))
    show(apply(logger, id(:get_process_metadata), []))
    show(apply(id(:erts_internal), id(:cmp_term), [1, 1.0]))
    show(apply(id(:erts_internal), :map_next, [0, %{a: 1}, []]))
    show(apply(id(:init), id(:get_argument), [:no_such_flag]))
    show(is_list(apply(id(:init), :get_arguments, [])))
    show(apply(id(:net_kernel), :dflag_unicode_io, [self()]))
    show(caught(fn -> apply(id(:init), id(:nope), [1]) end))
  end

  # The functions of a native package. On BEAM they return an error, so each
  # dynamic result is compared with the result of a direct call.
  defp package do
    m = id(:mana_json_native)
    decoded = :mana_json_native.decode("[1,2]")
    encoded = :mana_json_native.encode(%{"a" => [1]})
    show(m.decode("[1,2]") == decoded)
    show(apply(m, id(:encode), [%{"a" => [1]}]) == encoded)
    show(apply(:mana_json_native, :decode, ["[1,2]"]) == decoded)
    show(apply(:mana_json_native, :decode, id(["[1,2]"])) == decoded)
    show(apply(:mana_json_native, id(:decode), ["[1,2]"]) == decoded)
    show(Enum.map(["[1,2]"], &:mana_json_native.decode/1) == [decoded])
    show(:erlang.make_fun(m, id(:encode), 1).(%{"a" => [1]}) == encoded)
    show(:erlang.function_exported(m, :decode, 1))
    show(caught(fn -> apply(m, id(:nope), []) end))
    show(caught(fn -> :mana_json_native.nope(id(1)) end))
    show(caught(fn -> (&:mana_json_native.nope/2).(1, 2) end))
  end

  defp show(x), do: :erlang.display(x)

  defp caught(f) do
    f.()
  catch
    class, reason -> {class, reason}
  end

  # Keeps the value unknown to the compiler.
  defp id(x), do: :erlang.binary_to_term(:erlang.term_to_binary(x))
end
