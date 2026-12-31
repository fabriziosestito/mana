defmodule Conf.Dispatch.Custom do
  def dispatch(entries, from, message) do
    for {pid, _} <- entries, pid != from, do: send(pid, {:custom, message})
    :ok
  end
end

defmodule Conf.Dispatch do
  @moduledoc """
  A `{Module, Function, Args}` tuple whose module is known only at run time, as in
  `Phoenix.PubSub`.
  """

  def go do
    {:ok, _} = Registry.start_link(keys: :duplicate, name: Conf.Dispatch.Registry)
    {:ok, _} = Registry.register(Conf.Dispatch.Registry, "topic", nil)
    IO.inspect(broadcast("topic", :none, 1))
    IO.inspect(broadcast("topic", :none, 2, Conf.Dispatch.Custom))
    IO.inspect(broadcast("topic", self(), 3))
    IO.inspect(broadcast("nobody", :none, 4))
    IO.inspect(messages())
    pubsub()
  end

  def dispatch(entries, from, message) do
    for {pid, _} <- entries, pid != from, do: send(pid, {:default, message})
    :ok
  end

  defp pubsub do
    {:ok, _} = Application.ensure_all_started(:phoenix_pubsub)

    {:ok, _} =
      Supervisor.start_link([{Phoenix.PubSub, name: Conf.Dispatch.PubSub}],
        strategy: :one_for_one
      )

    :ok = Phoenix.PubSub.subscribe(Conf.Dispatch.PubSub, "topic")
    IO.inspect(Phoenix.PubSub.broadcast(Conf.Dispatch.PubSub, "topic", {:hello, 1}))
    IO.inspect(Phoenix.PubSub.broadcast_from(Conf.Dispatch.PubSub, self(), "topic", :not_me))
    IO.inspect(Phoenix.PubSub.local_broadcast(Conf.Dispatch.PubSub, "topic", {:hello, 2}))
    IO.inspect(messages())
  end

  defp broadcast(topic, from, message, dispatcher \\ __MODULE__) do
    Registry.dispatch(Conf.Dispatch.Registry, topic, {dispatcher, :dispatch, [from, message]})
  end

  defp messages do
    receive do
      message -> [message | messages()]
    after
      0 -> []
    end
  end
end
