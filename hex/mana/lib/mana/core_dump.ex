defmodule Mana.CoreDump do
  @moduledoc """
  This module extracts textual Core Erlang from a compiled `.beam` file.

  It reads the `debug_info` chunk. The project must be compiled with
  `debug_info: true`. This is the Mix default outside `:prod`. The module asks
  the compiler backend for the Core Erlang form and prints it with
  `Mana.CoreText`. `manac` parses this format.
  """

  @doc """
  The version of the text that `dump!/2` writes. Caches of core files are stale
  when it changes.
  """
  def format_version, do: 4

  def dump!(beam_path, out_path) do
    beam = File.read!(beam_path)

    case :beam_lib.chunks(beam, [:debug_info]) do
      {:ok, {_module, [{:debug_info, {:debug_info_v1, backend, data}}]}} ->
        case backend.debug_info(:core_v1, :elixir, data, []) do
          {:ok, core} ->
            # The cache is shared between builds. A rename never shows a part of a file.
            tmp = "#{out_path}.#{System.pid()}.#{System.unique_integer([:positive])}"

            File.write!(
              tmp,
              :unicode.characters_to_binary(Mana.CoreText.format(annotate(core, beam)))
            )

            File.rename!(tmp, out_path)

          {:error, reason} ->
            Mix.raise("could not get Core Erlang from #{beam_path}: #{inspect(reason)}")
        end

      {:ok, {_module, [{:debug_info, :no_debug_info}]}} ->
        Mix.raise("""
        #{beam_path} was compiled without debug_info.

        Ensure your project does not disable it, e.g. in mix.exs:

            elixirc_options: [debug_info: true]
        """)

      {:error, :beam_lib, reason} ->
        Mix.raise("could not read #{beam_path}: #{inspect(reason)}")
    end
  end

  # What `:erlang.fun_info/1` tells about the funs of the module, and the Core
  # Erlang does not: the digest of the module, and the index of each fun.
  defp annotate(core, beam) do
    {:ok, {_module, md5}} = :beam_lib.md5(beam)

    {:ok, {_module, [{~c"FunT", table}, {:atoms, atoms}]}} =
      :beam_lib.chunks(beam, [~c"FunT", :atoms], [:allow_missing_chunks])

    :cerl.set_ann(core, md5: :binary.decode_unsigned(md5), funs: funs(table, Map.new(atoms)))
  end

  defp funs(:missing_chunk, _atoms), do: []

  defp funs(<<_count::32, entries::binary>>, atoms) do
    for <<name::32, arity::32, _label::32, index::32, free::32, _uniq::32 <- entries>> do
      {Map.fetch!(atoms, name), arity - free, index}
    end
  end
end
