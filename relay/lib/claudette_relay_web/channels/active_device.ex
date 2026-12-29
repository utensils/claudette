defmodule ClaudetteRelayWeb.ActiveDevice do
  @moduledoc """
  Re-checks the device of an open control socket (PROTOCOL.md 6.5).

  The socket is authenticated once, at connect, and outlives its access
  token; a revoke closes it only as a side effect (`Devices.revoked/2`),
  which may have failed. So every join, and every event of the device
  channel, asks here first.
  """

  alias ClaudetteRelay.Devices
  alias ClaudetteRelay.Realtime.Notify
  alias ClaudetteRelayWeb.Errors

  @doc "Whether the socket's device is still active in its account."
  def active?(%Phoenix.Socket{assigns: %{account_id: account_id, device_id: device_id}}),
    do: Devices.active_in_account?(account_id, device_id)

  @doc "The Channels error for an inactive device."
  def error, do: Errors.channel(:device_revoked)

  @doc "Closes the device's sockets with 4010, as the revoke should have done."
  def close(%Phoenix.Socket{assigns: %{family_id: family_id}}),
    do: Notify.disconnect_families([family_id])

  @doc "For `join/3`: `:ok`, or closes the socket and returns the join error."
  def check_join(socket) do
    if active?(socket) do
      :ok
    else
      close(socket)
      {:error, error()}
    end
  end
end
