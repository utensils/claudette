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
               "invite_codes" => false,
               "mailbox" => false,
               "pages" => false
             },
             "limits" => %{
               "pipe_max_bytes" => 1_073_741_824,
               "pipe_max_seconds" => 14_400,
               "pipe_frame_max_bytes" => 65_535,
               "account_daily_pipe_bytes" => 10_737_418_240,
               "mailbox_item_max_bytes" => 8_388_608,
               "mailbox_max_recipients" => 256,
               "mailbox_max_expiry_seconds" => 2_592_000,
               "mailbox_account_stored_bytes" => 268_435_456,
               "mailbox_pending_per_device" => 500,
               "page_max_bytes" => 8_388_608,
               "page_max_expiry_seconds" => 2_592_000,
               "account_live_pages" => 100,
               "account_page_bytes" => 268_435_456
             }
           }
  end

  test "a feature switched on but not implemented is still reported off", %{conn: conn} do
    all_on = Map.new(Capabilities.features(), &{&1, true})
    with_env(:features, all_on)

    features =
      conn |> get("/.well-known/claudette-relay") |> json_response(200) |> Map.get("features")

    assert map_size(features) == length(Capabilities.features())

    # Phases 1 to 3 implement pipe, direct_wss, teams, invite_codes and
    # mailbox (oidc also needs an issuer, below). iroh is not implemented, and push needs
    # credentials (none here; see push_test.exs): both stay off whatever the
    # switch says.
    for name <- ~w(iroh push) do
      assert features[name] == false, name
    end

    for name <- ~w(pipe direct_wss teams invite_codes mailbox pages) do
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

  test "pages is reported, with its content origin, only when switched on and configured",
       %{conn: conn} do
    body = conn |> get("/.well-known/claudette-relay") |> json_response(200)
    assert body["features"]["pages"] == false
    refute Map.has_key?(body, "pages")

    with_env(:features, Map.new(Capabilities.features(), &{&1, true}))

    body = build_conn() |> get("/.well-known/claudette-relay") |> json_response(200)
    assert body["features"]["pages"] == true
    assert body["pages"] == %{"content_origin" => "https://pages.example.net"}

    # 22.2: a content host on the relay's own host, on any port, keeps pages off.
    for host <- [
          "relay.example.com",
          "https://relay.example.com:8443",
          "https://RELAY.example.com"
        ] do
      with_env(:pages, content_host: host, cdn_hosts: [])
      body = build_conn() |> get("/.well-known/claudette-relay") |> json_response(200)
      assert body["features"]["pages"] == false, host
      refute Map.has_key?(body, "pages")
    end

    # No content host, or one that is not https (outside localhost): off.
    for host <- [nil, "http://pages.example.net", "https://pages.example.net/sub"] do
      with_env(:pages, content_host: host, cdn_hosts: [])
      body = build_conn() |> get("/.well-known/claudette-relay") |> json_response(200)
      assert body["features"]["pages"] == false, inspect(host)
    end
  end

  test "reports configured limits", %{conn: conn} do
    limits = Application.fetch_env!(:claudette_relay, :limits)
    with_env(:limits, %{limits | pipe_max_seconds: 60})

    body = conn |> get("/.well-known/claudette-relay") |> json_response(200)

    assert body["limits"]["pipe_max_seconds"] == 60
  end

  test "the mailbox flag and an operator's lowered mailbox limits", %{conn: conn} do
    with_env(:features, Map.new(Capabilities.features(), &{&1, true}))

    limits = Application.fetch_env!(:claudette_relay, :limits)

    with_env(:limits, %{
      limits
      | mailbox_item_max_bytes: 1_048_576,
        mailbox_pending_per_device: 100
    })

    doc = conn |> get("/.well-known/claudette-relay") |> json_response(200)
    assert doc["features"]["mailbox"] == true
    assert doc["limits"]["mailbox_item_max_bytes"] == 1_048_576
    assert doc["limits"]["mailbox_pending_per_device"] == 100
  end

  defp with_env(key, value) do
    previous = Application.get_env(:claudette_relay, key)
    Application.put_env(:claudette_relay, key, value)
    on_exit(fn -> Application.put_env(:claudette_relay, key, previous) end)
  end
end
