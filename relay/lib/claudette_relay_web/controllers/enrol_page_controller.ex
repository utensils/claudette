defmodule ClaudetteRelayWeb.EnrolPageController do
  @moduledoc """
  `GET /enrol`: where an enrolment QR code points (PROTOCOL.md 6.4). The
  secret is in the URL fragment, which never reaches the relay; this page only
  tells the user to scan from inside Claudette.
  """
  use ClaudetteRelayWeb, :controller

  alias ClaudetteRelayWeb.OidcController

  def show(conn, _params) do
    OidcController.page(
      conn,
      200,
      "Add a device",
      "<p>Scan this code from inside Claudette, with the device you want to add.</p>"
    )
  end
end
