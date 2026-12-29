defmodule Mana.CoreDump do
  @moduledoc """
  This module extracts textual Core Erlang from a compiled `.beam` file.

  It reads the `debug_info` chunk. The project must be compiled with
  `debug_info: true`. This is the Mix default outside `:prod`. The module asks
  the compiler backend for the Core Erlang form and pretty-prints it with
  `:core_pp`. The result is the same textual format that `erlc +to_core`
  emits. `manac` parses this format.
  """

  @doc """
  The version of the text that `dump!/2` writes. Caches of core files are stale
  when it changes.
  """
  def format_version, do: 2

  def dump!(beam_path, out_path) do
    case :beam_lib.chunks(String.to_charlist(beam_path), [:debug_info]) do
      {:ok, {_module, [{:debug_info, {:debug_info_v1, backend, data}}]}} ->
        case backend.debug_info(:core_v1, :elixir, data, []) do
          {:ok, core} ->
            # The cache is shared between builds. A rename never shows a part of a file.
            tmp = "#{out_path}.#{System.pid()}.#{System.unique_integer([:positive])}"
            File.write!(tmp, :unicode.characters_to_binary(:core_pp.format(core)))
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
end
