defmodule ClaudetteRelayWeb.UserChannel do
  @moduledoc """
  `user:<account_id>` (PROTOCOL.md 7.3 to 7.5): presence of the account's own
  devices and device-log update notices. Any socket of an active device of the
  account may join. Presence meta is exactly `device_id`, `online_at`,
  `connectable` and `app_version`; nothing else (7.5).
  """

  use ClaudetteRelayWeb, :channel

  alias ClaudetteRelay.Protocol.Encoding
  alias ClaudetteRelay.Realtime.DeviceRegistry
  alias ClaudetteRelayWeb.{ActiveDevice, Errors, Presence}

  @doc "Internal topic on which a device channel tells this channel its `connectable`."
  def control_topic(device_id), do: "internal:presence:" <> Encoding.b64(device_id)

  @impl true
  def join("user:" <> account_id, payload, socket) do
    if account_id == socket.assigns.account_id do
      with :ok <- ActiveDevice.check_join(socket) do
        version = payload["app_version"]
        version = if is_binary(version) and byte_size(version) in 1..64, do: version, else: nil
        send(self(), :after_join)
        {:ok, assign(socket, :app_version, version)}
      end
    else
      {:error, %{code: "unauthorized_topic", message: Errors.message(:unauthorized_topic)}}
    end
  end

  @impl true
  def handle_info(:after_join, socket) do
    device_id = socket.assigns.device_id
    :ok = Phoenix.PubSub.subscribe(ClaudetteRelay.PubSub, control_topic(device_id))

    connectable = DeviceRegistry.connectable?(device_id)

    {:ok, _} =
      Presence.track(socket, Encoding.b64(device_id), %{
        device_id: Encoding.b64(device_id),
        online_at: System.system_time(:millisecond),
        connectable: connectable,
        app_version: socket.assigns.app_version
      })

    push(socket, "presence_state", Presence.list(socket))
    {:noreply, assign(socket, :connectable, connectable)}
  end

  def handle_info(:connectable_changed, socket) do
    connectable = DeviceRegistry.connectable?(socket.assigns.device_id)

    if connectable == socket.assigns[:connectable] do
      {:noreply, socket}
    else
      key = Encoding.b64(socket.assigns.device_id)
      Presence.update(socket, key, &Map.put(&1, :connectable, connectable))
      {:noreply, assign(socket, :connectable, connectable)}
    end
  end

  @impl true
  def handle_in(_event, _payload, socket),
    do: {:reply, {:error, Errors.channel(:invalid_request)}, socket}
end
