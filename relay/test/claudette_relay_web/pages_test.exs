defmodule ClaudetteRelayWeb.PagesTest do
  @moduledoc """
  Pages (PROTOCOL.md 22): the signed operations on the relay origin, the
  content host, reports, takedown, expiry and the feature flag.
  """
  use ClaudetteRelay.RelayCase

  import ClaudetteRelay.PageFixtures
  import Ecto.Query, only: [from: 2]

  alias ClaudetteRelay.{Devices, Pages, Repo}
  alias ClaudetteRelay.Pages.ContentHost
  alias ClaudetteRelay.Schemas.{Page, PageReport}
  alias ClaudetteRelayWeb.Content.HTML

  @html "<!DOCTYPE html><html><body><p>page-marker-7f3a</p><script>1</script></body></html>"
  @fixed_headers [
    {"x-robots-tag", "noindex, nofollow, noarchive"},
    {"referrer-policy", "no-referrer"},
    {"x-content-type-options", "nosniff"},
    {"cache-control", "private, no-store"},
    {"cross-origin-resource-policy", "same-origin"},
    {"permissions-policy",
     "camera=(), microphone=(), geolocation=(), usb=(), payment=(), clipboard-read=()"},
    {"strict-transport-security", "max-age=31536000"}
  ]

  setup do
    features_on()
    ctx = account_with_root(TestDevice.a())
    Map.put(ctx, :dev, ctx.root)
  end

  defp error_code(conn), do: conn.resp_body |> Jason.decode!() |> get_in(["error", "code"])

  defp assert_content_headers(conn) do
    for {name, value} <- @fixed_headers do
      assert get_resp_header(conn, name) == [value], "#{name} on #{conn.status}"
    end

    assert [_policy] = get_resp_header(conn, "content-security-policy")
    assert get_resp_header(conn, "set-cookie") == []
  end

  describe "the relay origin" do
    test "never serves a page path", ctx do
      id = page_id()
      publish!(ctx, ctx.dev, id, @html)
      blob_id = page_id()

      publish!(ctx, ctx.dev, blob_id, seal(@html, :crypto.strong_rand_bytes(32), blob_id),
        mode: :private_link
      )

      for path <- [
            path(:public, id),
            path(:public, id) <> "/doc",
            path(:private_link, blob_id),
            path(:private_link, blob_id) <> "/blob",
            path(:private_link, blob_id) <> "/frame"
          ] do
        conn = get(build_conn(), path)
        assert conn.status == 404, path
        assert error_code(conn) == "not_found"
        refute conn.resp_body =~ "page-marker-7f3a"
      end
    end
  end

  describe "publish" do
    test "a public page is served in the publisher frame, and its document only framed", ctx do
      id = page_id()

      assert %{"url" => url, "revision" => 1, "expires_at" => expires_at} =
               publish!(ctx, ctx.dev, id, @html)

      assert url == "https://pages.example.net" <> path(:public, id)
      refute url =~ "#"
      assert is_integer(expires_at)

      frame = content(:get, path(:public, id))
      assert frame.status == 200
      assert_content_headers(frame)
      assert get_resp_header(frame, "content-security-policy") == [HTML.frame_policy()]
      assert frame.resp_body =~ ~s(sandbox="allow-scripts allow-popups")
      assert frame.resp_body =~ ~s(referrerpolicy="no-referrer")
      assert frame.resp_body =~ ~s(src="#{path(:public, id)}/doc")
      assert frame.resp_body =~ ~s(href="#{path(:public, id)}/report")
      assert frame.resp_body =~ "Sean"
      assert frame.resp_body =~ "not verified"
      # The account fingerprint of the root (device A, section 19).
      assert frame.resp_body =~ "80550 84038 13966 57820 24000 48639"
      refute frame.resp_body =~ "page-marker-7f3a"

      doc = content(:get, path(:public, id) <> "/doc", [{"sec-fetch-dest", "iframe"}])
      assert doc.status == 200
      assert doc.resp_body == @html
      assert_content_headers(doc)
      assert get_resp_header(doc, "content-security-policy") == [ContentHost.document_policy()]
      assert ["text/html; charset=utf-8"] = get_resp_header(doc, "content-type")

      # Opened directly: back to the frame.
      direct = content(:get, path(:public, id) <> "/doc", [{"sec-fetch-dest", "document"}])
      assert direct.status == 303
      assert get_resp_header(direct, "location") == [path(:public, id)]
      assert_content_headers(direct)
      refute direct.resp_body =~ "page-marker-7f3a"

      # No Sec-Fetch-Dest: the HTML, still under the sandbox directive.
      bare = content(:get, path(:public, id) <> "/doc")
      assert bare.status == 200
      assert [policy] = get_resp_header(bare, "content-security-policy")
      assert policy =~ "sandbox allow-scripts allow-popups"
    end

    test "a private link is served as a reader, a blob and a shell", ctx do
      id = page_id()
      key = :crypto.strong_rand_bytes(32)
      blob = seal(@html, key, id)

      assert %{"url" => url} = publish!(ctx, ctx.dev, id, blob, mode: :private_link)
      assert url == "https://pages.example.net" <> path(:private_link, id)

      reader = content(:get, path(:private_link, id))
      assert reader.status == 200
      assert_content_headers(reader)
      assert get_resp_header(reader, "content-security-policy") == [HTML.reader_policy()]
      assert reader.resp_body =~ ~s(<script src="/_/reader.js" defer></script>)
      # The same bytes for every link: no page id in it.
      refute reader.resp_body =~ Encoding.b64(id)
      other = page_id()
      publish!(ctx, ctx.dev, other, seal(@html, key, other), mode: :private_link)
      assert content(:get, path(:private_link, other)).resp_body == reader.resp_body

      got = content(:get, path(:private_link, id) <> "/blob")
      assert got.status == 200
      assert got.resp_body == blob
      assert get_resp_header(got, "content-type") == ["application/octet-stream"]
      assert_content_headers(got)

      shell = content(:get, path(:private_link, id) <> "/frame")
      assert shell.status == 200
      assert get_resp_header(shell, "content-security-policy") == [ContentHost.document_policy()]
      assert shell.resp_body =~ "claudette-page"
      assert shell.resp_body =~ "e.source !== window.parent"

      js = content(:get, "/_/reader.js")
      assert js.status == 200
      assert ["text/javascript" <> _] = get_resp_header(js, "content-type")
      assert_content_headers(js)

      # The other mode's paths do not serve it.
      assert content(:get, path(:public, id)).status == 404
      assert content(:get, path(:public, id) <> "/doc").status == 404
    end

    test "the identical publish retried returns the same answer and changes nothing", ctx do
      id = page_id()
      body = upload(ctx, ctx.dev, id, @html)
      first = body |> post_upload(ctx.tokens.access_token) |> json_response(200)
      second = body |> post_upload(ctx.tokens.access_token) |> json_response(200)
      assert first == second
      assert Repo.aggregate(Page, :count) == 1

      # Any other publish of a stored id is refused.
      other = upload(ctx, ctx.dev, id, @html <> " ")
      assert other |> post_upload(ctx.tokens.access_token) |> error_code() == "invalid_request"
    end

    test "checks the body and the operation", ctx do
      id = page_id()
      token = ctx.tokens.access_token

      wrong_origin = upload(ctx, ctx.dev, id, @html, origin: "https://other.example.com")
      assert wrong_origin |> post_upload(token) |> error_code() == "invalid_request"

      skewed =
        upload(ctx, ctx.dev, id, @html, issued_at: System.system_time(:millisecond) - 200_000)

      conn = post_upload(skewed, token)
      assert conn.status == 400
      assert error_code(conn) == "clock_skew"

      forged = upload(ctx, ctx.dev, id, @html, signer: TestDevice.b())
      conn = post_upload(forged, token)
      assert conn.status == 403
      assert error_code(conn) == "signature_invalid"

      wrong_hash = upload(ctx, ctx.dev, id, @html, content_hash: :binary.copy(<<1>>, 32))
      assert wrong_hash |> post_upload(token) |> error_code() == "invalid_request"

      too_long =
        upload(ctx, ctx.dev, id, @html,
          expires_at: System.system_time(:millisecond) + 31 * 86_400_000
        )

      assert too_long |> post_upload(token) |> error_code() == "invalid_request"

      revision_two = upload(ctx, ctx.dev, id, @html, revision: 2)
      assert revision_two |> post_upload(token) |> error_code() == "invalid_request"

      not_utf8 = upload(ctx, ctx.dev, id, <<0xFF, 0xFE>>)
      assert not_utf8 |> post_upload(token) |> error_code() == "invalid_request"

      bad_blob = upload(ctx, ctx.dev, id, <<2>> <> :binary.copy(<<0>>, 40), mode: :private_link)
      assert bad_blob |> post_upload(token) |> error_code() == "invalid_request"

      short_blob = upload(ctx, ctx.dev, id, <<1>> <> :binary.copy(<<0>>, 27), mode: :private_link)
      assert short_blob |> post_upload(token) |> error_code() == "invalid_request"

      other_account = account_with_root(TestDevice.b(), "Other")
      mismatch = upload(ctx, ctx.dev, id, @html, account_bin: other_account.account_bin)
      assert mismatch |> post_upload(token) |> error_code() == "invalid_request"

      assert "garbage" |> post_upload(token) |> error_code() == "invalid_request"

      assert upload(ctx, ctx.dev, id, @html)
             |> post_upload(token, "application/octet-stream")
             |> error_code() == "invalid_request"

      # Nothing was stored.
      assert Repo.aggregate(Page, :count) == 0
    end

    test "a body over the cap is refused by its length", ctx do
      put_limits(%{page_max_bytes: 100})
      big = :binary.copy("a", 200)
      conn = ctx |> upload(ctx.dev, page_id(), big) |> post_upload(ctx.tokens.access_token)
      assert error_code(conn) == "page_too_large"
      assert conn.status == 413

      huge = :binary.copy("a", 100 + 65_536 + 1)
      conn = huge |> post_upload(ctx.tokens.access_token)
      assert conn.status == 413
      assert error_code(conn) == "page_too_large"
    end

    test "the account caps hold, and a takedown does not free a slot", ctx do
      put_limits(%{account_live_pages: 2, account_page_bytes: 1_000})
      [a, b, c] = [page_id(), page_id(), page_id()]
      publish!(ctx, ctx.dev, a, @html)
      publish!(ctx, ctx.dev, b, @html)

      conn = ctx |> upload(ctx.dev, c, @html) |> post_upload(ctx.tokens.access_token)
      assert conn.status == 409
      assert error_code(conn) == "too_many_pages"

      assert :ok = Pages.takedown(a)
      conn = ctx |> upload(ctx.dev, c, @html) |> post_upload(ctx.tokens.access_token)
      assert error_code(conn) == "too_many_pages"

      # Unpublishing frees one.
      ctx
      |> upload(ctx.dev, b, "", op: :unpublish)
      |> post_upload(ctx.tokens.access_token)
      |> json_response(200)

      publish!(ctx, ctx.dev, c, @html)

      # Bytes: 1000 per account.
      put_limits(%{account_live_pages: 10, account_page_bytes: 1_000})
      big = String.duplicate("x", 1_000 - byte_size(@html) + 1)
      conn = ctx |> upload(ctx.dev, page_id(), big) |> post_upload(ctx.tokens.access_token)
      assert error_code(conn) == "too_many_pages"
    end

    test "a pre-enrolment token or a revoked device cannot publish", ctx do
      pre = ClaudetteRelay.Tokens.issue_pair(ctx.account_id, nil)
      conn = ctx |> upload(ctx.dev, page_id(), @html) |> post_upload(pre.access_token)
      assert error_code(conn) == "pre_enrolment_only"

      phone = TestDevice.new("Phone")
      phone_tokens = enrol(ctx.account_id, ctx.root, phone)
      {:ok, _} = Devices.append(ctx.account_id, revoke_entry(ctx.account_id, ctx.root, phone))

      # Its token is revoked too; the device check is what a still-valid token would meet.
      conn = ctx |> upload(phone, page_id(), @html) |> post_upload(phone_tokens.access_token)
      assert conn.status in [401, 403]

      token = %ClaudetteRelay.Schemas.Token{account_id: ctx.account_id, device_id: phone.ed_pub}
      body = upload(ctx, phone, page_id(), @html)

      assert Pages.apply_upload(token, body, System.system_time(:millisecond)) ==
               {:error, :device_revoked}
    end
  end

  describe "republish and unpublish" do
    test "republish replaces the content under the same URL", ctx do
      id = page_id()
      %{"url" => url} = publish!(ctx, ctx.dev, id, @html)

      new = "<p>second</p>"

      assert %{"url" => ^url, "revision" => 2} =
               publish!(ctx, ctx.dev, id, new, op: :republish, revision: 2)

      assert content(:get, path(:public, id) <> "/doc", [{"sec-fetch-dest", "iframe"}]).resp_body ==
               new

      # Any other active device of the account may republish.
      phone = TestDevice.new("Phone")
      phone_tokens = enrol(ctx.account_id, ctx.root, phone)

      assert %{"revision" => 3} =
               publish!(ctx, phone, id, "<p>third</p>",
                 op: :republish,
                 revision: 3,
                 access_token: phone_tokens.access_token
               )

      assert [%{"device_id" => device_id}] =
               build_conn()
               |> put_req_header("authorization", "Bearer " <> ctx.tokens.access_token)
               |> get("/api/v1/pages")
               |> json_response(200)
               |> Map.fetch!("pages")

      assert device_id == phone.device_id

      stale = upload(ctx, ctx.dev, id, new, op: :republish, revision: 3)
      conn = post_upload(stale, ctx.tokens.access_token)
      assert conn.status == 409
      assert error_code(conn) == "revision_conflict"

      wrong_mode =
        upload(ctx, ctx.dev, id, <<1>> <> :binary.copy(<<0>>, 40),
          op: :republish,
          revision: 4,
          mode: :private_link
        )

      conn = post_upload(wrong_mode, ctx.tokens.access_token)
      assert conn.status == 404
      assert error_code(conn) == "not_found"
    end

    test "another account's page is not found", ctx do
      id = page_id()
      publish!(ctx, ctx.dev, id, @html)
      other = account_with_root(TestDevice.b(), "Other")

      for {op, rev, body} <- [{:republish, 2, @html}, {:unpublish, 1, ""}] do
        conn =
          other
          |> upload(other.root, id, body, op: op, revision: rev)
          |> post_upload(other.tokens.access_token)

        assert conn.status == 404
        assert error_code(conn) == "not_found"
      end
    end

    test "unpublish checks the mode", ctx do
      id = page_id()
      publish!(ctx, ctx.dev, id, @html)

      conn =
        ctx
        |> upload(ctx.dev, id, "", op: :unpublish, mode: :private_link)
        |> post_upload(ctx.tokens.access_token)

      assert conn.status == 404
      assert error_code(conn) == "not_found"
      assert content(:get, path(:public, id)).status == 200
    end

    test "unpublish deletes the content; the id is not reused", ctx do
      id = page_id()
      publish!(ctx, ctx.dev, id, @html)

      unknown = content(:get, path(:public, page_id()))

      bad = upload(ctx, ctx.dev, id, "", op: :unpublish, revision: 2)
      assert bad |> post_upload(ctx.tokens.access_token) |> error_code() == "revision_conflict"

      nonzero = upload(ctx, ctx.dev, id, "", op: :unpublish, expires_at: 5)
      assert nonzero |> post_upload(ctx.tokens.access_token) |> error_code() == "invalid_request"

      assert %{} ==
               ctx
               |> upload(ctx.dev, id, "", op: :unpublish)
               |> post_upload(ctx.tokens.access_token)
               |> json_response(200)

      assert Repo.one(from p in Page, where: p.page_id == ^id, select: p.content) == nil

      # Identical to an unknown id, on every path.
      for suffix <- ["", "/doc", "/report"] do
        conn = content(:get, path(:public, id) <> suffix, [{"sec-fetch-dest", "iframe"}])
        assert conn.status == 404
        assert conn.resp_body == unknown.resp_body
        assert_content_headers(conn)
      end

      again = upload(ctx, ctx.dev, id, @html)
      assert again |> post_upload(ctx.tokens.access_token) |> error_code() == "invalid_request"

      re = upload(ctx, ctx.dev, id, @html, op: :republish, revision: 2)
      assert re |> post_upload(ctx.tokens.access_token) |> error_code() == "not_found"
    end
  end

  describe "rate limits" do
    test "publish, republish and unpublish share a per-account limit", ctx do
      put_keyword(:rate_limits, pages_post_account: {2, 3_600})
      publish!(ctx, ctx.dev, page_id(), @html)
      publish!(ctx, ctx.dev, page_id(), @html)

      conn = ctx |> upload(ctx.dev, page_id(), @html) |> post_upload(ctx.tokens.access_token)
      assert conn.status == 429
      assert error_code(conn) == "rate_limited"
      assert [_] = get_resp_header(conn, "retry-after")
    end

    test "the listing has a per-device limit", ctx do
      put_keyword(:rate_limits, pages_list_device: {2, 60})

      list = fn ->
        build_conn()
        |> put_req_header("authorization", "Bearer " <> ctx.tokens.access_token)
        |> get("/api/v1/pages")
      end

      assert list.().status == 200
      assert list.().status == 200
      conn = list.()
      assert conn.status == 429
      assert error_code(conn) == "rate_limited"
    end
  end

  describe "listing" do
    test "lists live and taken-down pages, capped", ctx do
      [a, b, c] = [page_id(), page_id(), page_id()]
      publish!(ctx, ctx.dev, a, @html)

      publish!(ctx, ctx.dev, b, seal(@html, :crypto.strong_rand_bytes(32), b),
        mode: :private_link
      )

      publish!(ctx, ctx.dev, c, @html)
      :ok = Pages.takedown(b)

      ctx
      |> upload(ctx.dev, c, "", op: :unpublish)
      |> post_upload(ctx.tokens.access_token)
      |> json_response(200)

      list = fn ->
        build_conn()
        |> put_req_header("authorization", "Bearer " <> ctx.tokens.access_token)
        |> get("/api/v1/pages")
        |> json_response(200)
        |> Map.fetch!("pages")
      end

      pages = list.()
      assert length(pages) == 2
      by_id = Map.new(pages, &{&1["page_id"], &1})
      assert by_id[Encoding.b64(a)]["state"] == "live"
      assert by_id[Encoding.b64(a)]["mode"] == "public"
      assert by_id[Encoding.b64(b)]["state"] == "taken_down"
      assert by_id[Encoding.b64(b)]["mode"] == "private_link"
      assert by_id[Encoding.b64(a)]["revision"] == 1
      assert by_id[Encoding.b64(a)]["device_id"] == ctx.dev.device_id

      put_limits(%{account_live_pages: 1})
      assert length(list.()) == 1
    end

    test "needs a token", _ctx do
      conn = get(build_conn(), "/api/v1/pages")
      assert conn.status == 401
    end
  end

  describe "takedown" do
    test "every path answers 410, and republish is refused", ctx do
      pub = page_id()
      link = page_id()
      publish!(ctx, ctx.dev, pub, @html)

      publish!(ctx, ctx.dev, link, seal(@html, :crypto.strong_rand_bytes(32), link),
        mode: :private_link
      )

      assert :ok = Pages.takedown(pub)
      assert :ok = Pages.takedown(link)

      for path <- [
            path(:public, pub),
            path(:public, pub) <> "/doc",
            path(:public, pub) <> "/report",
            path(:private_link, link),
            path(:private_link, link) <> "/blob",
            path(:private_link, link) <> "/frame",
            path(:private_link, link) <> "/report"
          ] do
        conn = content(:get, path, [{"sec-fetch-dest", "iframe"}])
        assert conn.status == 410, path
        assert conn.resp_body =~ "removed this page"
        refute conn.resp_body =~ "page-marker-7f3a"
        assert_content_headers(conn)
      end

      post =
        content(
          :post,
          path(:public, pub) <> "/report",
          [{"content-type", "application/x-www-form-urlencoded"}],
          "reason=spam"
        )

      assert post.status == 410

      conn =
        ctx
        |> upload(ctx.dev, pub, "<p>x</p>", op: :republish, revision: 2)
        |> post_upload(ctx.tokens.access_token)

      assert conn.status == 410
      assert error_code(conn) == "page_taken_down"

      # Unpublishing it keeps the 410.
      ctx
      |> upload(ctx.dev, pub, "", op: :unpublish)
      |> post_upload(ctx.tokens.access_token)
      |> json_response(200)

      assert content(:get, path(:public, pub)).status == 410

      assert Pages.takedown(page_id()) == {:error, :not_found}
    end

    test "the operator commands take a page down and list reports", ctx do
      id = page_id()
      publish!(ctx, ctx.dev, id, @html)
      :ok = Pages.report(id, :public, "phishing", "fake bank login")

      assert {:ok, listing} = ClaudetteRelay.PagesCli.run(["reports"])
      assert listing =~ Encoding.b64(id)
      assert listing =~ "phishing: 1"
      assert listing =~ "fake bank login"

      assert {:ok, line} = ClaudetteRelay.PagesCli.run(["takedown", Encoding.b64(id)])
      refute line =~ Encoding.b64(id)
      assert content(:get, path(:public, id)).status == 410

      assert {:error, _} = ClaudetteRelay.PagesCli.run(["takedown", "not-an-id"])
      assert {:error, _} = ClaudetteRelay.PagesCli.run(["takedown", Encoding.b64(page_id())])
      assert {:error, _} = ClaudetteRelay.PagesCli.run(["nope"])
    end
  end

  describe "expiry" do
    test "an expired page is not served, and the sweeper deletes it", ctx do
      id = page_id()
      publish!(ctx, ctx.dev, id, @html)
      later = DateTime.add(DateTime.utc_now(), 8, :day)

      assert Pages.lookup(id, :public, later) == :not_found
      assert Pages.sweep(DateTime.utc_now()) == 0
      assert ClaudetteRelay.Sweeper.sweep(later)["pages"] == 1
      assert content(:get, path(:public, id)).status == 404
    end
  end

  describe "reports" do
    test "need no sign-in, and are rate limited per IP", ctx do
      id = page_id()
      publish!(ctx, ctx.dev, id, @html)

      form = content(:get, path(:public, id) <> "/report")
      assert form.status == 200
      assert form.resp_body =~ ~s(<form method="post">)
      assert get_resp_header(form, "content-security-policy") == [HTML.frame_policy()]
      assert_content_headers(form)

      submit = fn body ->
        content(
          :post,
          path(:public, id) <> "/report",
          [{"content-type", "application/x-www-form-urlencoded"}],
          body
        )
      end

      for _ <- 1..10 do
        conn = submit.("reason=phishing&details=" <> URI.encode_www_form("a fake sign-in"))
        assert conn.status == 200
        assert conn.resp_body =~ "Thank you"
        assert_content_headers(conn)
      end

      limited = submit.("reason=spam")
      assert limited.status == 429
      assert [_] = get_resp_header(limited, "retry-after")
      assert_content_headers(limited)

      page = Repo.get!(Page, id)
      assert page.reports_total == 10
      assert page.reports_phishing == 10
    end

    test "a report must come from the content origin", ctx do
      id = page_id()
      publish!(ctx, ctx.dev, id, @html)
      form = [{"content-type", "application/x-www-form-urlencoded"}]

      post = fn headers ->
        content(:post, path(:public, id) <> "/report", form ++ headers, "reason=spam")
      end

      assert post.([{"sec-fetch-site", "cross-site"}]).status == 403
      assert post.([{"sec-fetch-site", "same-site"}]).status == 403

      assert post.([{"sec-fetch-site", "cross-site"}, {"origin", "https://pages.example.net"}]).status ==
               403

      assert post.([{"origin", "https://evil.example"}]).status == 403
      assert post.([{"origin", "null"}]).status == 403
      assert Repo.get!(Page, id).reports_total == 0

      assert post.([{"sec-fetch-site", "same-origin"}]).status == 200
      assert post.([{"origin", "https://pages.example.net"}]).status == 200
      assert post.([]).status == 200
      assert Repo.get!(Page, id).reports_total == 3
    end

    test "a bad report is refused", ctx do
      id = page_id()
      publish!(ctx, ctx.dev, id, @html)

      post = fn body ->
        content(
          :post,
          path(:public, id) <> "/report",
          [{"content-type", "application/x-www-form-urlencoded"}],
          body
        )
      end

      assert post.("reason=nonsense").status == 400
      assert post.("details=x").status == 400
      assert post.("reason=spam&details=" <> String.duplicate("a", 2_001)).status == 400
      # An oversized body.
      assert post.("reason=spam&details=" <> String.duplicate("a", 9_000)).status == 400
      assert Repo.get!(Page, id).reports_total == 0
    end

    test "counts are always kept; the first 50 and the newest 50 are stored", ctx do
      id = page_id()
      publish!(ctx, ctx.dev, id, @html)

      for n <- 1..100, do: :ok = Pages.report(id, :public, "spam", "r#{n}")
      page = Repo.get!(Page, id)
      assert page.reports_total == 100
      refute page.reports_capped
      assert Repo.aggregate(from(r in PageReport, where: r.page_id == ^id), :count) == 100

      for n <- 101..130, do: :ok = Pages.report(id, :public, "malware", "r#{n}")
      page = Repo.get!(Page, id)
      assert page.reports_total == 130
      assert page.reports_spam == 100
      assert page.reports_malware == 30
      assert page.reports_capped

      seqs =
        Repo.all(from r in PageReport, where: r.page_id == ^id, order_by: r.seq, select: r.seq)

      assert seqs == Enum.to_list(1..50) ++ Enum.to_list(81..130)
    end
  end

  describe "with pages off" do
    test "every route answers feature_disabled", ctx do
      id = page_id()
      publish!(ctx, ctx.dev, id, @html)
      put_env(:features, Map.put(Application.get_env(:claudette_relay, :features), :pages, false))

      for conn <- [
            get(build_conn(), "/api/v1/pages"),
            build_conn()
            |> put_req_header("authorization", "Bearer " <> ctx.tokens.access_token)
            |> get("/api/v1/pages"),
            post_upload(upload(ctx, ctx.dev, page_id(), @html), ctx.tokens.access_token),
            build_conn()
            |> put_req_header("content-type", "application/vnd.claudette.page-op")
            |> post("/api/v1/pages", "")
          ] do
        assert conn.status == 404
        assert error_code(conn) == "feature_disabled"
      end

      for {method, path} <- [
            {:get, path(:public, id)},
            {:get, path(:public, id) <> "/doc"},
            {:get, path(:public, id) <> "/report"},
            {:post, path(:public, id) <> "/report"},
            {:get, path(:private_link, id)},
            {:get, path(:private_link, id) <> "/blob"},
            {:get, path(:private_link, id) <> "/frame"},
            {:get, "/_/reader.js"},
            {:get, "/_/page.css"},
            {:get, "/anything"}
          ] do
        conn = content(method, path, [{"sec-fetch-dest", "iframe"}])
        assert conn.status == 404
        assert conn.resp_body =~ "feature_disabled"
        refute conn.resp_body =~ "page-marker-7f3a"
        assert_content_headers(conn)
      end

      robots = content(:get, "/robots.txt")
      assert robots.status == 200
      assert robots.resp_body == "User-agent: *\nDisallow: /\n"
    end

    test "feature_disabled comes before the Accept and token checks", _ctx do
      put_env(:features, Map.put(Application.get_env(:claudette_relay, :features), :pages, false))

      for accept <- ["text/html", "application/xml", "*/*"] do
        conn = build_conn() |> put_req_header("accept", accept) |> get("/api/v1/pages")
        assert conn.status == 404, accept
        assert error_code(conn) == "feature_disabled"
      end
    end

    test "a content host on the relay's host keeps pages off", _ctx do
      put_env(:pages, content_host: "https://relay.example.com:8443", cdn_hosts: [])
      refute ClaudetteRelay.Capabilities.enabled?(:pages)
      assert get(build_conn(), "/api/v1/pages") |> error_code() == "feature_disabled"
      assert content(:get, "/_/reader.js").status == 404
    end
  end

  describe "the publisher bar" do
    test "strips format characters from the name and isolates it and the fingerprint" do
      rlo = <<0x202E::utf8>>
      zwsp = <<0x200B::utf8>>
      lri = <<0x2066::utf8>>
      ctx = account_with_root(TestDevice.new("Mac"), "Mallory" <> rlo <> "gnp.exe" <> zwsp <> lri)
      id = page_id()
      publish!(ctx, ctx.root, id, @html)

      body = content(:get, path(:public, id)).resp_body
      refute body =~ rlo
      refute body =~ zwsp
      refute body =~ lri
      assert body =~ "<bdi>Mallorygnp.exe</bdi>"
      assert body =~ ~s(<bdi dir="ltr">#{Layouts.fingerprint(ctx.root.ed_pub)}</bdi>)
    end

    test "a name made only of format characters shows as no name" do
      assert HTML.display_name(<<0x202E::utf8, 0x200F::utf8>>) == ""
      assert HTML.display_name("Sean") == "Sean"
      assert HTML.display_name(<<0xFF>>) == ""
    end
  end

  describe "the content endpoint" do
    test "binds its port only with pages switched on and a content host" do
      alias ClaudetteRelayWeb.ContentEndpoint
      refute ContentEndpoint.start?(false, "pages.example.net", true)
      refute ContentEndpoint.start?(true, nil, true)
      refute ContentEndpoint.start?(true, "", true)
      assert ContentEndpoint.start?(true, "pages.example.net", true)
      # Not serving (tests): started, binds nothing.
      assert ContentEndpoint.start?(false, nil, false)
    end

    test "a crash answers a fixed 500 with every header", ctx do
      id = page_id()
      publish!(ctx, ctx.dev, id, @html)
      # A broken setting makes the document policy raise.
      put_env(:pages, content_host: "https://pages.example.net", cdn_hosts: :broken)

      {conn, log} =
        ExUnit.CaptureLog.with_log(fn ->
          content(:get, path(:public, id) <> "/doc", [{"sec-fetch-dest", "iframe"}])
        end)

      assert conn.status == 500
      assert_content_headers(conn)
      refute conn.resp_body =~ "page-marker-7f3a"
      assert log =~ "content host request failed"
      refute log =~ Encoding.b64(id)
    end

    test "answers 404 for any other Host", ctx do
      id = page_id()
      publish!(ctx, ctx.dev, id, @html)

      for host <- ["relay.example.com", "evil.example", "pages.example.net.evil.example"] do
        conn = content(:get, path(:public, id), [], nil, host)
        assert conn.status == 404, host
        refute conn.resp_body =~ "Sean"
        assert_content_headers(conn)
      end

      assert content(:get, path(:public, id), [], nil, "PAGES.example.net").status == 200
    end
  end

  describe "the content host" do
    test "every response carries the 22.2 headers", ctx do
      id = page_id()
      publish!(ctx, ctx.dev, id, @html)
      put_keyword(:rate_limits, content_load_ip: {1_000, 60})

      requests = [
        {:get, "/robots.txt", nil},
        {:get, "/_/page.css", nil},
        {:get, "/_/reader.js", nil},
        {:get, "/nothing/here", nil},
        {:delete, path(:public, id), nil},
        {:post, path(:public, id), "x"},
        {:get, path(:public, id) <> "/doc/extra", nil},
        {:get, "/p/not-a-page-id", nil},
        {:get, "/p/" <> String.duplicate("A", 21) <> "B", nil},
        {:get, path(:public, page_id()), nil},
        {:head, path(:public, id), nil},
        {:get, path(:public, id), nil},
        {:get, path(:public, id) <> "/report", nil}
      ]

      for {method, path, body} <- requests do
        headers = [{"cookie", "a=b"}] ++ if(body, do: [{"content-type", "text/plain"}], else: [])
        conn = content(method, path, headers, body)
        assert_content_headers(conn)
        assert conn.status in [200, 404], "#{method} #{path}: #{conn.status}"
      end

      unknown = content(:get, "/nothing/here")
      assert unknown.status == 404
      assert get_resp_header(unknown, "content-security-policy") == ["default-src 'none'"]
    end

    test "page loads are rate limited per IP", ctx do
      id = page_id()
      publish!(ctx, ctx.dev, id, @html)
      put_keyword(:rate_limits, content_load_ip: {3, 60})

      for _ <- 1..3, do: assert(content(:get, path(:public, id)).status == 200)
      limited = content(:get, path(:public, id))
      assert limited.status == 429
      assert_content_headers(limited)
    end

    test "no HSTS over a plain http content origin", ctx do
      put_env(:pages, content_host: "http://localhost:4001", cdn_hosts: [])
      id = page_id()
      publish!(ctx, ctx.dev, id, @html)
      conn = content(:get, path(:public, id))
      assert conn.status == 200
      assert get_resp_header(conn, "strict-transport-security") == []
    end
  end
end
