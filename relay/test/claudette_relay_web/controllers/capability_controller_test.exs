defmodule ClaudetteRelayWeb.CapabilityControllerTest do
  # Not async: some tests change application env.
  use ClaudetteRelayWeb.ConnCase, async: false

  alias ClaudetteRelay.Capabilities

  test "serves the capability document", %{conn: conn} do
    conn = get(conn, "/.well-known/claudette-relay")

    assert get_resp_header(conn, "cache-control") == ["max-age=300"]
    assert ["application/json" <> _] = get_resp_header(conn, "content-type")

    assert json_response(conn, 200) == %{
             "protocol" => "claudette-relay",
             "versions" => [1],
             "server_version" => to_string(Application.spec(:claudette_relay, :vsn)),
             "features" => %{
               "pipe" => false,
               "direct_wss" => false,
               "iroh" => false,
               "push" => false,
               "teams" => false,
               "oidc" => false,
               "invite_codes" => false
             },
             "limits" => %{
               "pipe_max_bytes" => 1_073_741_824,
               "pipe_max_seconds" => 14_400,
               "pipe_frame_max_bytes" => 65_535,
               "account_daily_pipe_bytes" => 10_737_418_240
             }
           }
  end

  test "a feature switched on but not implemented is still reported off", %{conn: conn} do
    all_on = Map.new(Capabilities.features(), &{&1, true})
    with_env(:features, all_on)

    features =
      conn |> get("/.well-known/claudette-relay") |> json_response(200) |> Map.get("features")

    assert map_size(features) == length(Capabilities.features())

    # Phases 1 and 2 implement pipe, direct_wss, teams and invite_codes (oidc
    # also needs an issuer, below). iroh is not implemented, and push needs
    # credentials (none here; see push_test.exs): both stay off whatever the
    # switch says.
    for name <- ~w(iroh push) do
      assert features[name] == false, name
    end

    for name <- ~w(pipe direct_wss teams invite_codes) do
      assert features[name] == true, name
    end
  end

  test "oidc is reported only when switched on and configured", %{conn: conn} do
    with_env(:features, Map.new(Capabilities.features(), &{&1, true}))
    with_env(:oidc, nil)

    body = conn |> get("/.well-known/claudette-relay") |> json_response(200)
    assert body["features"]["oidc"] == false
    refute Map.has_key?(body, "oidc")

    with_env(:oidc, %{
      issuer: "https://idp.example.com",
      client_id: "c",
      client_secret: "s",
      display_name: "Acme SSO"
    })

    body = build_conn() |> get("/.well-known/claudette-relay") |> json_response(200)
    assert body["features"]["oidc"] == true
    assert body["oidc"] == %{"display_name" => "Acme SSO"}
  end

  test "reports configured limits", %{conn: conn} do
    limits = Application.fetch_env!(:claudette_relay, :limits)
    with_env(:limits, %{limits | pipe_max_seconds: 60})

    body = conn |> get("/.well-known/claudette-relay") |> json_response(200)

    assert body["limits"]["pipe_max_seconds"] == 60
  end

  defp with_env(key, value) do
    previous = Application.get_env(:claudette_relay, key)
    Application.put_env(:claudette_relay, key, value)
    on_exit(fn -> Application.put_env(:claudette_relay, key, previous) end)
  end
end
