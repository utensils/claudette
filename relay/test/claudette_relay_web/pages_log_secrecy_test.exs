defmodule ClaudetteRelayWeb.PagesLogSecrecyTest do
  @moduledoc """
  Page ids, page content, blobs and report text never reach the log
  (PROTOCOL.md 22.1, D83). Runs publish, republish, unpublish, listing,
  every content-host path (in process and over a real listener), reports
  and takedown with the logger at `:debug`, failures mixed in, and searches
  the captured log for every form of each secret.
  """
  use ClaudetteRelay.RelayCase

  import ClaudetteRelay.PageFixtures
  import ExUnit.CaptureLog

  alias ClaudetteRelay.Pages

  @marker "secret-page-body-91c2"
  @report_marker "secret-report-text-55ab"

  setup do
    features_on()
    previous = Logger.level()
    Logger.configure(level: :debug)
    on_exit(fn -> Logger.configure(level: previous) end)
    ctx = account_with_root(TestDevice.a())
    Map.put(ctx, :dev, ctx.root)
  end

  defp forms(bin) do
    [
      Encoding.b64(bin),
      Base.url_encode64(bin),
      Base.encode64(bin),
      Base.encode16(bin, case: :lower),
      Base.encode16(bin, case: :upper),
      inspect(bin),
      inspect(:binary.bin_to_list(bin))
    ]
  end

  defp start_content_listener do
    pid =
      start_supervised!(
        {Bandit,
         plug: ClaudetteRelayWeb.ContentEndpoint,
         scheme: :http,
         ip: :loopback,
         port: 0,
         startup_log: false},
        id: make_ref()
      )

    {:ok, {_ip, port}} = ThousandIsland.listener_info(pid)
    port
  end

  defp http_get(port, path, headers \\ []) do
    {:ok, _} = Application.ensure_all_started(:inets)
    url = ~c"http://127.0.0.1:#{port}#{path}"
    headers = Enum.map(headers, fn {k, v} -> {String.to_charlist(k), String.to_charlist(v)} end)
    {:ok, {{_, status, _}, _headers, body}} = :httpc.request(:get, {url, headers}, [], [])
    {status, to_string(body)}
  end

  test "no page id, content, blob or report text is logged", ctx do
    public_id = page_id()
    link_id = page_id()
    key = :crypto.strong_rand_bytes(32)
    html = "<html><body>#{@marker}</body></html>"
    blob = seal(html, key, link_id)

    log =
      capture_log([level: :debug], fn ->
        port = start_content_listener()
        # The listener answers only for the content origin's host.
        put_env(:pages,
          content_host: "http://127.0.0.1:#{port}",
          cdn_hosts: ["cdn.jsdelivr.net"]
        )

        publish!(ctx, ctx.dev, public_id, html)
        publish!(ctx, ctx.dev, link_id, blob, mode: :private_link)

        # Failures: a retry with other content, a forged signature, a wrong
        # revision, a malformed body.
        post_upload(upload(ctx, ctx.dev, public_id, html <> "x"), ctx.tokens.access_token)

        post_upload(
          upload(ctx, ctx.dev, page_id(), html, signer: TestDevice.b()),
          ctx.tokens.access_token
        )

        post_upload(
          upload(ctx, ctx.dev, public_id, html, op: :republish, revision: 9),
          ctx.tokens.access_token
        )

        post_upload(blob, ctx.tokens.access_token)

        publish!(ctx, ctx.dev, public_id, html <> " ", op: :republish, revision: 2)

        build_conn()
        |> put_req_header("authorization", "Bearer " <> ctx.tokens.access_token)
        |> get("/api/v1/pages")
        |> json_response(200)

        for {mode, id} <- [{:public, public_id}, {:private_link, link_id}],
            suffix <- ["", "/doc", "/blob", "/frame", "/report", "/nope"] do
          content(:get, path(mode, id) <> suffix, [{"sec-fetch-dest", "iframe"}])
          http_get(port, path(mode, id) <> suffix, [{"sec-fetch-dest", "iframe"}])
        end

        content(
          :post,
          path(:public, public_id) <> "/report",
          [{"content-type", "application/x-www-form-urlencoded"}],
          "reason=phishing&details=" <> @report_marker
        )

        content(
          :post,
          path(:public, public_id) <> "/report",
          [{"content-type", "application/x-www-form-urlencoded"}],
          "reason=bogus&details=" <> @report_marker
        )

        {:ok, _} = ClaudetteRelay.PagesCli.run(["takedown", Encoding.b64(public_id)])
        http_get(port, path(:public, public_id))
        content(:get, path(:public, public_id) <> "/doc")

        post_upload(
          upload(ctx, ctx.dev, public_id, "<p>again</p>", op: :republish, revision: 3),
          ctx.tokens.access_token
        )

        post_upload(
          upload(ctx, ctx.dev, link_id, "", op: :unpublish, mode: :private_link),
          ctx.tokens.access_token
        )

        http_get(port, path(:private_link, link_id) <> "/blob")

        # Page paths sent to the relay origin by mistake.
        get(build_conn(), path(:public, public_id))
        get(build_conn(), path(:private_link, link_id) <> "/blob")

        # With pages off.
        put_env(
          :features,
          Map.put(Application.get_env(:claudette_relay, :features), :pages, false)
        )

        http_get(port, path(:private_link, link_id))
        Pages.sweep()
        ClaudetteRelay.Sweeper.sweep()
      end)

    # The flow did log: the content host logs requests without their path.
    assert log =~ "content GET"
    assert log =~ "POST /api/v1/pages"

    secrets =
      forms(public_id) ++
        forms(link_id) ++
        forms(key) ++
        forms(blob) ++
        [@marker, @report_marker, Base.encode16(@marker, case: :lower)]

    for secret <- secrets do
      refute String.contains?(log, secret), "the log contains #{inspect(secret)}"
    end
  end
end
