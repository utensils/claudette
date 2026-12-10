defmodule ClaudetteRelay.Pages.ContentHostTest do
  @moduledoc "The content host's origin rules and document policy (PROTOCOL.md 22.2)."
  use ExUnit.Case, async: false

  import ExUnit.CaptureLog

  alias ClaudetteRelay.Pages.ContentHost

  @relay "https://relay.example.com"

  test "accepts a hostname or an origin on another host" do
    assert ContentHost.check("pages.example.net", @relay) == {:ok, "https://pages.example.net"}

    assert ContentHost.check("https://Pages.Example.NET/", @relay) ==
             {:ok, "https://pages.example.net"}

    assert ContentHost.check("https://pages.example.net:8443", @relay) ==
             {:ok, "https://pages.example.net:8443"}

    # Plain http only on loopback, for development.
    assert ContentHost.check("http://localhost:4001", "http://127.0.0.1:4000") ==
             {:ok, "http://localhost:4001"}

    assert ContentHost.check("http://127.0.0.1:4001", "http://localhost:4000") ==
             {:ok, "http://127.0.0.1:4001"}
  end

  test "refuses the relay's own host, on any port" do
    for value <- [
          "relay.example.com",
          "https://relay.example.com",
          "https://relay.example.com:4443",
          "https://RELAY.example.com"
        ] do
      assert ContentHost.check(value, @relay) == {:error, :same_host}, value
    end

    assert ContentHost.check("http://localhost:4001", "http://localhost:4000") ==
             {:error, :same_host}
  end

  test "an IPv4 address only as a dotted quad, compared canonically" do
    for value <- [
          "http://2130706433:4001",
          "http://0x7f000001:4001",
          "http://127.1:4001",
          "http://0177.0.0.1:4001",
          "https://pages.0x12",
          "https://pages.123"
        ] do
      assert ContentHost.check(value, "http://127.0.0.1:4000") == {:error, :numeric_host}, value
    end

    assert ContentHost.check("https://10.0.0.5:8443", "https://10.0.0.5") == {:error, :same_host}
    # A relay origin spelled another way is still the same host.
    assert ContentHost.check("http://127.0.0.1:4001", "http://127.1:4000") == {:error, :same_host}
    assert ContentHost.check("https://10.0.0.6", "https://10.0.0.5") == {:ok, "https://10.0.0.6"}
  end

  test "refuses what is not a plain origin" do
    assert ContentHost.check(nil, @relay) == {:error, :unset}
    assert ContentHost.check("http://pages.example.net", @relay) == {:error, :insecure}

    for value <- [
          "https://pages.example.net/p",
          "https://pages.example.net?x=1",
          "https://user@pages.example.net",
          "ftp://pages.example.net",
          "https://pag es.example.net",
          "https://pages_example.net",
          ""
        ] do
      assert {:error, _} = ContentHost.check(value, @relay), inspect(value)
    end

    assert ContentHost.check("https://[::1]:4001", @relay) == {:error, :ipv6_literal}
    long = String.duplicate("a", 60) |> List.duplicate(5) |> Enum.join(".")
    assert ContentHost.check(long <> ".net", @relay) == {:error, :too_long}
  end

  test "the registrable-domain heuristic compares the last two labels" do
    assert ContentHost.same_registrable_domain?("pages.example.net", "relay.example.net")
    assert ContentHost.same_registrable_domain?("example.net", "relay.example.net")
    refute ContentHost.same_registrable_domain?("pages.example.org", "relay.example.net")
    refute ContentHost.same_registrable_domain?("localhost", "localhost")
    refute ContentHost.same_registrable_domain?("127.0.0.1", "127.0.0.2")
  end

  describe "at boot" do
    setup do
      previous = Application.get_env(:claudette_relay, :pages)
      on_exit(fn -> Application.put_env(:claudette_relay, :pages, previous) end)
    end

    test "warns when the hosts share a registrable domain" do
      Application.put_env(:claudette_relay, :pages, content_host: "pages.example.com")

      log = capture_log([level: :warning], fn -> ContentHost.log_config_problems(true) end)
      assert log =~ "shares a registrable domain"
      assert ContentHost.valid?()
    end

    test "says why pages stays off when switched on" do
      Application.put_env(:claudette_relay, :pages, content_host: "relay.example.com")

      log = capture_log([level: :error], fn -> ContentHost.log_config_problems(true) end)
      assert log =~ "pages is switched on but stays off"
      assert log =~ "the relay's own host"
      refute ContentHost.valid?()

      assert capture_log(fn -> ContentHost.log_config_problems(false) end) == ""
    end
  end

  test "the document policy is the D5 header policy with the content origin as ancestor" do
    # src/documents/csp.rs default_allowlist_policy_is_exact, with
    # frame-ancestors set to the content origin.
    assert ContentHost.document_policy(
             ["cdn.jsdelivr.net", "cdnjs.cloudflare.com", "unpkg.com"],
             "https://pages.example.net"
           ) ==
             "default-src 'none'; " <>
               "script-src 'unsafe-inline' 'unsafe-eval' https://cdn.jsdelivr.net https://cdnjs.cloudflare.com https://unpkg.com; " <>
               "style-src 'unsafe-inline' https://cdn.jsdelivr.net https://cdnjs.cloudflare.com https://unpkg.com https://fonts.googleapis.com; " <>
               "font-src data: https://cdn.jsdelivr.net https://cdnjs.cloudflare.com https://unpkg.com https://fonts.gstatic.com; " <>
               "img-src data: blob: https://cdn.jsdelivr.net https://cdnjs.cloudflare.com https://unpkg.com; " <>
               "media-src data: blob:; connect-src 'none'; form-action 'none'; base-uri 'none'; webrtc 'block'; " <>
               "frame-ancestors https://pages.example.net; " <>
               "sandbox allow-scripts allow-popups"

    # src/documents/csp.rs custom_allowlist_policy_is_exact.
    assert ContentHost.document_policy(["esm.sh"], "http://localhost:14253") ==
             "default-src 'none'; " <>
               "script-src 'unsafe-inline' 'unsafe-eval' https://esm.sh; " <>
               "style-src 'unsafe-inline' https://esm.sh https://fonts.googleapis.com; " <>
               "font-src data: https://esm.sh https://fonts.gstatic.com; " <>
               "img-src data: blob: https://esm.sh; " <>
               "media-src data: blob:; connect-src 'none'; form-action 'none'; base-uri 'none'; webrtc 'block'; " <>
               "frame-ancestors http://localhost:14253; " <>
               "sandbox allow-scripts allow-popups"
  end

  test "CDN hosts follow the app's host rule" do
    for good <- ["cdn.jsdelivr.net", "esm.sh", "a-b.example.co"] do
      assert ContentHost.valid_cdn_host?(good), good
    end

    for bad <- [
          "localhost",
          "https://cdn.example.com",
          "cdn.example.com:443",
          "cdn.example.com/x",
          "*.example.com",
          "CDN.example.com",
          "cdn.example.c0m",
          "a;b.com",
          "a'b.com",
          " cdn.example.com",
          ".com"
        ] do
      refute ContentHost.valid_cdn_host?(bad), bad
    end
  end
end
