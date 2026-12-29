defmodule ClaudetteRelayWeb.DeviceChannel do
  @moduledoc """
  `device:<device_id>` (PROTOCOL.md 7.3, 7.4): point-to-point delivery to one
  device, and that device's requests to the relay. Only a socket
  authenticated as that device may join, and only while it is active: every
  event re-checks that (`ActiveDevice`).
  """

  use ClaudetteRelayWeb, :channel

  alias ClaudetteRelay.{Devices, Enrolments, Push, Realtime, Teams}
  alias ClaudetteRelay.Protocol.Encoding
  alias ClaudetteRelay.Realtime.DeviceRegistry
  alias ClaudetteRelayWeb.{ActiveDevice, Errors}

  @impl true
  def join("device:" <> device_id, _payload, socket) do
    if device_id == Encoding.b64(socket.assigns.device_id) do
      with :ok <- ActiveDevice.check_join(socket) do
        {:ok, _} = DeviceRegistry.register(socket.assigns.device_id)
        # A rejoin starts non-connectable; the user channel re-reads the registry.
        notify_connectable(socket.assigns.device_id)
        {:ok, socket}
      end
    else
      {:error, %{code: "unauthorized_topic", message: Errors.message(:unauthorized_topic)}}
    end
  end

  @impl true
  def terminate(_reason, socket) do
    if device_id = socket.assigns[:device_id] do
      DeviceRegistry.unregister(device_id)
      notify_connectable(device_id)
    end

    :ok
  end

  # The reply goes out before the close, or the device would never see it.
  @impl true
  def handle_in(event, payload, socket) do
    case ActiveDevice.check(socket) do
      :active ->
        handle_event(event, payload, socket)

      :inactive ->
        reply_now(socket, {:error, ActiveDevice.error()})
        ActiveDevice.close(socket)
        {:noreply, socket}

      :unavailable ->
        ActiveDevice.drop(socket)
        {:noreply, socket}
    end
  end

  # Replies before this callback returns. A push with a null ref asked for no
  # reply, and `socket_ref/1` raises on it: what follows must still run.
  defp reply_now(%{ref: nil}, _reply), do: :ok
  defp reply_now(socket, reply), do: reply(socket_ref(socket), reply)

  # 6.5: this event appends revocations. New devices are added only through
  # enrol_approve, where the relay matches the key to the enrolment.
  #
  # A device that revokes itself gets its reply before the side effects.
  # Revoking the subject's tokens closes its sockets, here this one: a reply
  # returned after that would queue behind the close and never reach the
  # device, which needs it to know its entry was accepted. For any other
  # subject the side effects still come first, so the reply means they are
  # done.
  defp handle_event("device_log_append", %{"entry" => entry}, socket) do
    account_id = socket.assigns.account_id

    case Devices.append(account_id, entry, only: :revoke) do
      {:ok, %{head: head, parsed: %{subject: subject}} = result}
      when subject == socket.assigns.device_id ->
        reply_now(socket, {:ok, %{head: head}})
        Devices.after_append(account_id, result)
        {:noreply, socket}

      {:ok, result} ->
        Devices.after_append(account_id, result)
        respond({:ok, %{head: result.head}}, socket)

      {:error, _code} = error ->
        respond(error, socket)
    end
  end

  defp handle_event(event, payload, socket) when is_map(payload) do
    socket |> ctx() |> dispatch(event, payload) |> respond(socket)
  end

  defp handle_event(_event, _payload, socket), do: respond({:error, :invalid_request}, socket)

  defp ctx(socket),
    do: Map.take(socket.assigns, [:account_id, :account_bin, :device_id])

  defp dispatch(ctx, "connect_request", p), do: Realtime.connect_request(ctx, p)
  defp dispatch(ctx, "connect_response", p), do: Realtime.connect_response(ctx, p)
  defp dispatch(ctx, "connect_cancel", p), do: Realtime.connect_cancel(ctx, p)
  defp dispatch(ctx, "device_log_get", p), do: Realtime.device_log_get(ctx, p)

  defp dispatch(ctx, "enrol_ticket_create", p),
    do: Enrolments.create_ticket(ctx.account_id, ctx.device_id, p["kind"])

  defp dispatch(ctx, "enrol_ticket_revoke", %{"ticket_id" => id}) do
    with :ok <- Enrolments.revoke_ticket(ctx.account_id, id), do: {:ok, %{}}
  end

  defp dispatch(ctx, "enrol_approve", %{"enrolment_id" => id, "entry" => entry}),
    do: Enrolments.approve(ctx.account_id, ctx.device_id, id, entry)

  defp dispatch(ctx, "enrol_deny", %{"enrolment_id" => id}) do
    with :ok <- Enrolments.deny(ctx.account_id, ctx.device_id, id), do: {:ok, %{}}
  end

  defp dispatch(ctx, "presence_update", %{"connectable" => connectable})
       when is_boolean(connectable) do
    DeviceRegistry.set_connectable(ctx.device_id, connectable)
    notify_connectable(ctx.device_id)
    {:ok, %{}}
  end

  # 13: push registration (own device only) and host wakes (own account only).
  defp dispatch(ctx, "push_register", p), do: Push.register(ctx, p)
  defp dispatch(ctx, "push_wake", p), do: Push.wake(ctx, p)

  # 12.2: teams, sharing and invites.
  defp dispatch(ctx, "team_" <> _ = event, p), do: Teams.dispatch(event, ctx, p)

  defp dispatch(_ctx, _event, _payload), do: {:error, :invalid_request}

  # The user channel reads `DeviceRegistry.connectable?/1` itself, so its
  # presence meta always reflects every live device channel, not one event.
  defp notify_connectable(device_id) do
    Phoenix.PubSub.broadcast(
      ClaudetteRelay.PubSub,
      ClaudetteRelayWeb.UserChannel.control_topic(device_id),
      :connectable_changed
    )
  end

  defp respond({:ok, response}, socket), do: {:reply, {:ok, response}, socket}
  defp respond({:error, code}, socket), do: {:reply, {:error, Errors.channel(code)}, socket}
end
