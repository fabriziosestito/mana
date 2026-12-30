defmodule Mana.KernelSafeSup do
  @moduledoc false
  # The supervisor `kernel_safe_sup` of a native binary. The servers of `dets` and
  # `disk_log` start under it at the first use. `kernel:init(safe)` has the same
  # restart limits.

  @name {:local, :kernel_safe_sup}

  def start do
    # Without a link: the end of the main process must not end the supervisor.
    {:ok, _} = :gen_server.start(@name, :supervisor, {@name, __MODULE__, []}, [])
    :ok
  end

  def init([]), do: {:ok, {%{strategy: :one_for_one, intensity: 4, period: 3600}, []}}
end
