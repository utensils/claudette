defmodule ClaudetteRelayWeb.InvitePageController do
  @moduledoc """
  `GET /i/<invite_id>`: where a team invite link points (PROTOCOL.md 12.3).
  The secret and the inviter's fingerprint are in the URL fragment, which
  never reaches the relay. There is no browser guest (B9), so this page only
  tells the user to open the link in Claudette, and says nothing about the
  invite: not whether it exists, nor its team.
  """
  use ClaudetteRelayWeb, :controller

  alias ClaudetteRelay.Teams
  alias ClaudetteRelayWeb.{Errors, OidcController}

  def show(conn, _params) do
    if Teams.enabled?() do
      OidcController.page(
        conn,
        200,
        "Join a team",
        "<p>This is a Claudette team invite. Copy this link and paste it into Claudette to join.</p>"
      )
    else
      Errors.send_error(conn, :feature_disabled)
    end
  end
end
