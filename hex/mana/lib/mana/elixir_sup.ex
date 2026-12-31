defmodule Mana.ElixirSup do
  @moduledoc false
  # The supervisor `elixir_sup` of a native binary, for the processes that Elixir
  # starts under it at the first use. The servers of the compiler are not there.

  @name {:local, :elixir_sup}

  def start do
    # Without a link: the end of the main process must not end the supervisor.
    {:ok, _} = :gen_server.start(@name, :supervisor, {@name, __MODULE__, []}, [])
    :ok
  end

  def init([]), do: {:ok, {%{strategy: :one_for_one}, []}}
end
