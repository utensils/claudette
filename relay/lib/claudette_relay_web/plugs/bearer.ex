defmodule ClaudetteRelayWeb.Plugs.Bearer do
  @moduledoc """
  `Authorization: Bearer cra_...` (PROTOCOL.md 5.1). Assigns the token row as
  `conn.assigns.token`, or answers 401. Each action decides whether a
  pre-enrolment token is enough.

  A token bound to a device that is no longer active is refused with
  `token_revoked`, as if the revoke had already reached the token: the side
  effects of a revoke (`Devices.revoked/2`) may have failed, and no token
  outlives its device. A client then refreshes, falls back to 5.4 and learns
  `device_revoked` there.

  `device_check: :action` leaves the device check to the action. Only the
  mailbox uses it: 21.6 fixes its answer (`403 device_revoked`) and where in
  the order of a post the check comes.
  """

  @behaviour Plug

  alias ClaudetteRelay.Tokens
  alias ClaudetteRelayWeb.Errors

  @impl true
  def init(opts), do: Keyword.validate!(opts, device_check: :plug)

  @impl true
  def call(conn, opts) do
    with ["Bearer " <> value] <- Plug.Conn.get_req_header(conn, "authorization"),
         {:ok, token} <- Tokens.authenticate_access(String.trim(value)),
         :ok <- check_device(token, opts[:device_check]) do
      Plug.Conn.assign(conn, :token, token)
    else
      {:error, code} -> Errors.send_error(conn, code)
      _ -> Errors.send_error(conn, :token_invalid)
    end
  end

  defp check_device(_token, :action), do: :ok

  defp check_device(token, :plug),
    do: if(Tokens.device_active?(token), do: :ok, else: {:error, :token_revoked})
end
