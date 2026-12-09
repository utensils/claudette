defmodule ClaudetteRelayWeb.HealthControllerTest do
  use ClaudetteRelayWeb.ConnCase, async: true

  test "reports ok when the database answers", %{conn: conn} do
    conn = get(conn, "/healthz")

    assert json_response(conn, 200) == %{"status" => "ok"}
  end

  test "answers probes that do not accept JSON", %{conn: conn} do
    conn = conn |> put_req_header("accept", "text/html") |> get("/healthz")

    assert json_response(conn, 200) == %{"status" => "ok"}
  end
end
