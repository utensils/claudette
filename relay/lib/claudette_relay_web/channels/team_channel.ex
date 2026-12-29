defmodule ClaudetteRelayWeb.TeamChannel do
  @moduledoc """
  `team:<team_id>` (PROTOCOL.md 7.3, 12.2): presence of the devices members
  chose to share with the team (B8: presence is per team, never global).

  Any socket of a member account may join and receives the team's presence.
  Only a shared device is tracked; its meta is the 7.5 meta plus
  `account_id`. When the membership ends (leave or removal) every team
  channel of that account stops at once with `phx_close`, which drops its
  presence; when the device is unshared, its presence is dropped and the
  channel stays.
  """

  use ClaudetteRelayWeb, :channel

  alias ClaudetteRelay.Protocol.Encoding
  alias ClaudetteRelay.Realtime.DeviceRegistry
  alias ClaudetteRelay.Teams
  alias ClaudetteRelayWeb.{ActiveDevice, Errors, Presence, UserChannel}

  @impl true
  def join("team:" <> team_id, payload, socket) do
    %{account_id: account_id, device_id: device_id} = socket.assigns

    cond do
      not Teams.enabled?() ->
        {:error, Errors.channel(:feature_disabled)}

      not match?({:ok, _}, Encoding.uuid_to_bin(team_id)) ->
        unauthorized()

      true ->
        # Subscribe before the membership check: a removal, share change
        # or connectable change that lands in between still reaches this
        # process.
        subscribe(Teams.member_topic(team_id, account_id))
        subscribe(Teams.share_topic(team_id, device_id))
        subscribe(UserChannel.control_topic(device_id))

        with :ok <- ActiveDevice.check_join(socket),
             {:ok, true} <-
               ActiveDevice.join_lookup(socket, fn -> Teams.member?(team_id, account_id) end) do
          send(self(), :after_join)

          {:ok,
           assign(socket,
             team_id: team_id,
             app_version: app_version(payload),
             tracked: false,
             connectable: false
           )}
        else
          {:ok, false} -> unauthorized()
          {:error, _} = error -> error
        end
    end
  end

  defp unauthorized,
    do: {:error, %{code: "unauthorized_topic", message: Errors.message(:unauthorized_topic)}}

  # 12.2 gives the team join no payload; a client may send its version as it
  # does on `user:<account_id>` (7.5). Without it, `app_version` is null.
  defp app_version(%{"app_version" => v}) when is_binary(v) and byte_size(v) in 1..64, do: v
  defp app_version(_), do: nil

  defp subscribe(topic), do: :ok = Phoenix.PubSub.subscribe(ClaudetteRelay.PubSub, topic)

  @impl true
  def handle_info(:after_join, socket) do
    socket = sync(socket)
    push(socket, "presence_state", Presence.list(socket))
    {:noreply, socket}
  end

  def handle_info(:team_membership_ended, socket),
    do: {:stop, {:shutdown, :membership_ended}, socket}

  def handle_info(:team_share_changed, socket), do: {:noreply, sync(socket)}

  def handle_info(:connectable_changed, socket) do
    connectable = DeviceRegistry.connectable?(socket.assigns.device_id)

    if socket.assigns.tracked and connectable != socket.assigns.connectable do
      Presence.update(socket, key(socket), &Map.put(&1, :connectable, connectable))
      {:noreply, assign(socket, :connectable, connectable)}
    else
      {:noreply, socket}
    end
  end

  # Tracks the device while it is shared, and untracks it once it is not.
  # Re-reads the database, so it reflects the latest committed state rather
  # than one event.
  defp sync(socket) do
    %{team_id: team_id, device_id: device_id, tracked: tracked} = socket.assigns
    shared = Teams.shared?(team_id, device_id)

    cond do
      shared and not tracked ->
        connectable = DeviceRegistry.connectable?(device_id)

        {:ok, _} =
          Presence.track(socket, key(socket), %{
            device_id: key(socket),
            account_id: socket.assigns.account_id,
            online_at: System.system_time(:millisecond),
            connectable: connectable,
            app_version: socket.assigns.app_version
          })

        assign(socket, tracked: true, connectable: connectable)

      tracked and not shared ->
        :ok = Presence.untrack(socket, key(socket))
        assign(socket, tracked: false)

      true ->
        socket
    end
  end

  defp key(socket), do: Encoding.b64(socket.assigns.device_id)

  @impl true
  def handle_in(_event, _payload, socket),
    do: {:reply, {:error, Errors.channel(:invalid_request)}, socket}
end
