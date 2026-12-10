defmodule ClaudetteRelay.Realtime.DeviceRegistry do
  @moduledoc """
  Which devices have a joined `device:<id>` channel on this node, and whether
  each accepts connect requests (`connectable`, PROTOCOL.md 7.5). Each device
  channel process registers itself on join and leaves on exit.
  """

  @registry __MODULE__

  def child_spec(_), do: Registry.child_spec(keys: :duplicate, name: @registry)

  @doc "Registers the calling channel process for `device_id`."
  def register(device_id), do: Registry.register(@registry, device_id, %{connectable: false})

  @doc "Drops the calling process's registration, before its exit is seen."
  def unregister(device_id), do: Registry.unregister(@registry, device_id)

  @doc "Sets `connectable` for the calling process's registration."
  def set_connectable(device_id, connectable?) do
    # Duplicate-key registries cannot update a value in place.
    :ok = Registry.unregister(@registry, device_id)
    {:ok, _} = Registry.register(@registry, device_id, %{connectable: connectable?})
    :ok
  end

  @doc "Live channel processes of a device."
  def pids(device_id), do: for({pid, _} <- Registry.lookup(@registry, device_id), do: pid)

  @doc "Whether any channel of the device is online and connectable."
  def connectable?(device_id) do
    Enum.any?(Registry.lookup(@registry, device_id), fn {pid, value} ->
      value.connectable and Process.alive?(pid)
    end)
  end

  @doc "Whether the device has a live channel other than `pid`."
  def online_besides?(device_id, pid),
    do: Enum.any?(pids(device_id), &(&1 != pid and Process.alive?(&1)))
end
