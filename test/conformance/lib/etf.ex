defmodule Conf.Etf do
  @moduledoc """
  Conformance program for pids, references and external funs in the external
  term format. They must come back as the same term in the same program.
  """

  # A reference that BEAM wrote, and one with five words and a creation.
  @beam_ref <<131, 90, 3::16, 119, 13, "nonode@nohost", 0::32, 0x299FE::32, 0x1D720002::32,
              0x3B1B1935::32>>
  @long_ref <<131, 90, 5::16, 119, 13, "nonode@nohost", 7::32, 5::32, 4::32, 3::32, 2::32, 1::32>>

  def go do
    references()
    options()
    me = self()
    ref = make_ref()

    for t <- [me, ref, {me, [ref, me], %{me => ref}}, &Enum.map/2, [&String.length/1, &:lists.map/2]] do
      IO.inspect(round_trip(t) === t)
      IO.inspect(round_trip(t, [:safe]) === t)
    end

    # The terms still work.
    send(round_trip(me), {:to_me, round_trip(ref)})
    IO.inspect(receive(do: ({:to_me, ^ref} -> :got)))
    fun = round_trip(&String.upcase/1)
    IO.inspect({fun, fun.("ab")})

    {pid, monitor} = spawn_monitor(fn -> receive(do: (:stop -> :ok)) end)
    send(round_trip(pid), :stop)
    IO.inspect(receive(do: ({:DOWN, ^monitor, _, ^pid, reason} -> reason)))
    pids = for _ <- 1..200, do: spawn(fn -> :ok end)
    IO.inspect(round_trip(pids) == pids)

    # A collection runs while the runtime builds the list.
    rows = for i <- 1..50_000, do: {i, [i, "row"], [:a | i]}
    IO.inspect(round_trip(rows) == rows)

    # The tags and the sizes of BEAM.
    <<131, tag, _::binary>> = pid_bytes = :erlang.term_to_binary(me)
    IO.inspect({tag, byte_size(pid_bytes)})
    <<131, tag, _::binary>> = ref_bytes = :erlang.term_to_binary(ref)
    IO.inspect({tag, byte_size(ref_bytes)})
    IO.inspect(:erlang.term_to_binary(&Enum.map/2), limit: :infinity)

    # A function that no module has.
    unknown = <<131, 113, 119, 5, "nomod", 119, 4, "none", 97, 1>>
    IO.inspect(badarg(fn -> :erlang.binary_to_term(unknown, [:safe]) end))
    fun = :erlang.binary_to_term(unknown)
    IO.inspect(is_function(fun, 1))
    IO.inspect(try(do: fun.(1), rescue: (e -> e.__struct__)))

    for bytes <- [
          <<131, 88>>,
          <<131, 88, 97, 1, 0::96>>,
          <<131, 90, 0, 9, 119, 13, "nonode@nohost", 0::32>>,
          <<131, 113, 97, 1, 119, 1, "a", 97, 1>>,
          <<131, 113, 119, 1, "a", 119, 1, "a", 98, 1::32>>,
          # A map with the same key twice.
          <<131, 116, 2::32, 97, 1, 97, 2, 97, 1, 97, 3>>,
          <<131, 108, 1::32, 116, 2::32, 119, 1, "a", 97, 2, 119, 1, "a", 97, 2, 106>>
        ] do
      IO.inspect(badarg(fn -> :erlang.binary_to_term(bytes) end))
    end
  end

  # An option that BEAM does not know must not be lost: it can be a misspelt `safe`.
  defp options do
    bytes = :erlang.term_to_binary(1)

    for opts <- [[], [:safe, :safe], [:used, :safe], [:x], [:safe, :x], [:safe | :x], [x: 1], :x] do
      IO.inspect({opts, badarg(fn -> :erlang.binary_to_term(bytes, opts) end)})
    end

    for opts <- [
          [],
          [:deterministic],
          [:compressed],
          [compressed: 9],
          [compressed: 10],
          [minor_version: 2],
          [minor_version: 3],
          [:foo],
          [:deterministic, :foo],
          [:local, :deterministic],
          [:deterministic | :x],
          :deterministic
        ] do
      bytes = badarg(fn -> :erlang.term_to_binary({1.5, :a}, opts) end)
      IO.inspect({opts, bytes, badarg(fn -> :erlang.external_size({1.5, :a}, opts) end)})
    end
  end

  defp round_trip(t, opts \\ []), do: :erlang.binary_to_term(:erlang.term_to_binary(t), opts)

  defp badarg(fun) do
    fun.()
  rescue
    ArgumentError -> :badarg
  end

  defp references do
    for bytes <- [@beam_ref, @long_ref] do
      ref = :erlang.binary_to_term(bytes)
      IO.inspect(is_reference(ref))
      IO.inspect(ref == :erlang.binary_to_term(bytes))
      IO.inspect(:erlang.term_to_binary(ref) == bytes)
      IO.inspect(Process.demonitor(ref))
    end
    |> length()
    |> IO.inspect()

    refs = for(_ <- 1..1000, do: make_ref())
    IO.inspect(refs |> :erlang.term_to_binary() |> :erlang.binary_to_term() == refs)
    counter = :atomics.new(1, [])
    :ok = :atomics.put(counter, 1, 5)
    IO.inspect(counter |> :erlang.term_to_binary() |> :erlang.binary_to_term() |> :atomics.get(1))

    # The words that the first array has in another run of the program.
    other = :erlang.binary_to_term(local_ref(1, 0, 0x200))
    IO.inspect({is_reference(other), other == counter})
    IO.inspect(error(fn -> :atomics.get(other, 1) end))
    IO.inspect(error(fn -> :erlang.binary_to_term(local_ref(0x40000, 0, 0)) end))
  end

  defp error(fun) do
    fun.()
  rescue
    e -> e.__struct__
  end

  defp local_ref(first, second, third) do
    <<131, 90, 3::16, 119, 13, "nonode@nohost", 0::32, first::32, second::32, third::32>>
  end
end
