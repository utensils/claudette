defmodule ClaudetteRelayWeb.API.AccountController do
  @moduledoc "`GET /api/v1/account` (PROTOCOL.md 7.6)."
  use ClaudetteRelayWeb, :controller

  alias ClaudetteRelay.{Accounts, Devices}
  alias ClaudetteRelay.Protocol.Encoding

  def show(conn, _params) do
    token = conn.assigns.token
    account = Accounts.get(token.account_id)

    json(conn, %{
      account_id: account.id,
      display_name: account.display_name,
      device_id: token.device_id && Encoding.b64(token.device_id),
      head: Devices.head(account.id),
      oidc_linked: not is_nil(account.oidc_sub)
    })
  end
end
