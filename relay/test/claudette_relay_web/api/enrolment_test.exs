defmodule ClaudetteRelayWeb.API.EnrolmentTest do
  @moduledoc "Enrolment (PROTOCOL.md 6.4): root, tickets, redeem, approve, deny, poll, sign-in enrolment."
  use ClaudetteRelay.RelayCase

  @timeout 5_000

  import ClaudetteRelay.ChannelHelpers
  import Ecto.Query, only: [from: 2]

  alias ClaudetteRelay.{Accounts, Config, Devices, Tokens}
  alias Phoenix.Socket.Broadcast

  setup do
    features_on()
    :ok
  end

  defp post_json(path, body, token \\ nil) do
    conn = build_conn() |> put_req_header("content-type", "application/json")
    conn = if token, do: put_req_header(conn, "authorization", "Bearer " <> token), else: conn
    post(conn, path, Jason.encode!(body))
  end

  describe "root" do
    test "the first device posts its self-signed root and gets device-bound tokens" do
      {:ok, code} = Accounts.create_invite()

      %{"tokens" => pre, "account" => %{"account_id" => id}} =
        post_json("/api/v1/login/invite", %{code: code, display_name: "Sean"})
        |> json_response(200)

      dev = TestDevice.new()
      {entry, hash} = TestDevice.entry(dev, TestDevice.add_record(dev, dev, bin(id), 0))

      body =
        post_json("/api/v1/devices/root", %{entry: entry}, pre["access_token"])
        |> json_response(200)

      assert body["head"] == %{"seq" => 0, "hash" => Encoding.b64(hash)}
      assert body["tokens"]["device_id"] == dev.device_id
      # The pre-enrolment pair is rebound to the device.
      assert {:ok, %{device_id: device_id}} = Tokens.authenticate_access(pre["access_token"])
      assert device_id == dev.ed_pub

      assert %{"error" => %{"code" => "log_not_empty"}} =
               post_json("/api/v1/devices/root", %{entry: entry}, body["tokens"]["access_token"])
               |> json_response(409)
    end

    test "root posts are limited per account" do
      put_keyword(:rate_limits, root_post_account: {1, 3_600})
      {:ok, code} = Accounts.create_invite()

      %{"tokens" => pre} =
        post_json("/api/v1/login/invite", %{code: code, display_name: "Sean"})
        |> json_response(200)

      post_json("/api/v1/devices/root", %{entry: %{"record" => "bad"}}, pre["access_token"])

      assert %{"error" => %{"code" => "rate_limited"}} =
               post_json(
                 "/api/v1/devices/root",
                 %{entry: %{"record" => "bad"}},
                 pre["access_token"]
               )
               |> json_response(429)
    end
  end

  # An account with an approver E (the root) on its device channel.
  defp with_approver(_) do
    ctx = Fixtures.account_with_root(TestDevice.new("E"))
    ch = join_device(ctx.root, ctx.tokens)
    Map.put(ctx, :ch, ch)
  end

  defp create_ticket(ctx, kind \\ "device") do
    ref = push(ctx.ch, "enrol_ticket_create", %{"kind" => kind})
    assert_reply ref, :ok, ticket, @timeout
    ticket
  end

  defp redeem_body(dev, ticket_field, ticket_hash, opts \\ []) do
    {request, sig} =
      TestDevice.enrol_request(
        dev,
        Keyword.get(opts, :origin, Config.origin()),
        <<0::128>>,
        ticket_hash,
        opts[:issued_at]
      )

    Map.merge(ticket_field, %{
      device: TestDevice.device_json(dev),
      request: request,
      signature: sig
    })
  end

  defp redeem_with_code(dev, code, opts \\ []) do
    sent = String.replace(code, "-", "")

    post_json(
      "/api/v1/enrolments/redeem",
      redeem_body(dev, %{code: sent}, Keys.sha256(sent), opts)
    )
  end

  test "enrolment polls are limited per IP" do
    put_keyword(:rate_limits, enrolment_poll_ip: {1, 60})
    body = %{enrolment_id: Ecto.UUID.generate(), poll_secret: "x"}
    post_json("/api/v1/enrolments/poll", body)

    assert %{"error" => %{"code" => "rate_limited"}} =
             post_json("/api/v1/enrolments/poll", body) |> json_response(429)
  end

  describe "ticket enrolment" do
    setup :with_approver

    test "code: redeem, enrol_request to the creator, approve, approved exactly once", ctx do
      ticket = create_ticket(ctx)
      assert ticket.code =~ ~r/^[0-9A-Z]{4}-[0-9A-Z]{4}-[0-9A-Z]{4}$/
      assert ticket.expires_in == 600

      n = TestDevice.new("Pixel", 2)

      %{"enrolment_id" => eid, "poll_secret" => ps} =
        redeem_with_code(n, ticket.code) |> json_response(200)

      assert_push "enrol_request", req, @timeout
      assert req.enrolment_id == eid and req.via == "ticket" and req.ticket_id == ticket.ticket_id

      assert req.device == %{
               device_id: n.device_id,
               x25519_pub: Encoding.b64(n.x_pub),
               binding_sig: Encoding.b64(TestDevice.binding_sig(n)),
               device_kind: "mobile",
               name: "Pixel"
             }

      assert %{"status" => "pending"} =
               post_json("/api/v1/enrolments/poll", %{enrolment_id: eid, poll_secret: ps})
               |> json_response(200)

      entry = add_entry(ctx.account_id, ctx.root, n)

      assert_reply push(ctx.ch, "enrol_approve", %{"enrolment_id" => eid, "entry" => entry}),
                   :ok,
                   %{head: %{seq: 1}},
                   @timeout

      body =
        post_json("/api/v1/enrolments/poll", %{enrolment_id: eid, poll_secret: ps})
        |> json_response(200)

      assert body["status"] == "approved"
      assert body["tokens"]["device_id"] == n.device_id
      assert length(body["log"]) == 2

      assert %{"error" => %{"code" => "enrolment_expired"}} =
               post_json("/api/v1/enrolments/poll", %{enrolment_id: eid, poll_secret: ps})
               |> json_response(410)
    end

    test "a code typed loosely binds to the hash of its canonical form", ctx do
      ticket = create_ticket(ctx)
      canonical = String.replace(ticket.code, "-", "")
      typed = ticket.code |> String.downcase() |> String.replace("-", " ")
      body = redeem_body(TestDevice.new(), %{code: typed}, Keys.sha256(canonical))

      assert %{"enrolment_id" => _} =
               post_json("/api/v1/enrolments/redeem", body) |> json_response(200)
    end

    test "secret (QR): redeem with the 32 raw bytes", ctx do
      ticket = create_ticket(ctx)
      {:ok, raw} = Encoding.decode_b64(ticket.secret, 32)
      n = TestDevice.new()

      conn =
        post_json(
          "/api/v1/enrolments/redeem",
          redeem_body(n, %{secret: ticket.secret}, Keys.sha256(raw))
        )

      assert %{"enrolment_id" => _} = json_response(conn, 200)
    end

    test "a ticket is single use", ctx do
      ticket = create_ticket(ctx)
      assert json_response(redeem_with_code(TestDevice.new(), ticket.code), 200)

      assert %{"error" => %{"code" => "invalid_ticket"}} =
               json_response(redeem_with_code(TestDevice.new(), ticket.code), 400)
    end

    test "a request bound to another ticket is refused", ctx do
      ticket = create_ticket(ctx)
      n = TestDevice.new()

      body =
        redeem_body(n, %{code: String.replace(ticket.code, "-", "")}, Keys.sha256("OTHERCODE123"))

      assert %{"error" => %{"code" => "signature_invalid"}} =
               post_json("/api/v1/enrolments/redeem", body) |> json_response(400)
    end

    test "a request signed by another key is refused", ctx do
      ticket = create_ticket(ctx)
      n = TestDevice.new()
      sent = String.replace(ticket.code, "-", "")
      body = redeem_body(n, %{code: sent}, Keys.sha256(sent))
      body = %{body | signature: Encoding.b64(TestDevice.sign(TestDevice.new(), "x"))}

      assert %{"error" => %{"code" => "signature_invalid"}} =
               post_json("/api/v1/enrolments/redeem", body) |> json_response(400)
    end

    test "a request for another relay origin is refused", ctx do
      ticket = create_ticket(ctx)
      conn = redeem_with_code(TestDevice.new(), ticket.code, origin: "https://other.example.com")
      assert %{"error" => %{"code" => "signature_invalid"}} = json_response(conn, 400)
    end

    test "a stale issued_at is clock_skew", ctx do
      ticket = create_ticket(ctx)

      conn =
        redeem_with_code(TestDevice.new(), ticket.code,
          issued_at: System.system_time(:millisecond) - 600_000
        )

      assert %{"error" => %{"code" => "clock_skew"}} = json_response(conn, 400)
    end

    test "a known device is device_known", ctx do
      ticket = create_ticket(ctx)
      conn = redeem_with_code(ctx.root, ticket.code)
      assert %{"error" => %{"code" => "device_known"}} = json_response(conn, 409)
    end

    test "an expired ticket is ticket_expired", ctx do
      ticket = create_ticket(ctx)

      ClaudetteRelay.Repo.update_all(ClaudetteRelay.Schemas.EnrolTicket,
        set: [expires_at: DateTime.add(DateTime.utc_now(), -1)]
      )

      # The sweeper keeps an expired ticket, so the code stays exact.
      ClaudetteRelay.Sweeper.sweep()

      assert %{"error" => %{"code" => "ticket_expired"}} =
               json_response(redeem_with_code(TestDevice.new(), ticket.code), 410)
    end

    test "a revoked ticket is invalid", ctx do
      ticket = create_ticket(ctx)

      assert_reply push(ctx.ch, "enrol_ticket_revoke", %{"ticket_id" => ticket.ticket_id}),
                   :ok,
                   %{},
                   @timeout

      assert json_response(redeem_with_code(TestDevice.new(), ticket.code), 400)
    end

    test "server tickets live 60 minutes; at most five open", ctx do
      assert create_ticket(ctx, "server").expires_in == 3600
      for _ <- 1..4, do: create_ticket(ctx)

      assert_reply push(ctx.ch, "enrol_ticket_create", %{"kind" => "device"}),
                   :error,
                   %{
                     code: "too_many_tickets"
                   },
                   @timeout
    end

    test "approval requires an add record signed by the approving active device", ctx do
      ticket = create_ticket(ctx)
      n = TestDevice.new()
      %{"enrolment_id" => eid} = redeem_with_code(n, ticket.code) |> json_response(200)

      # Signed by a key that is not in the log.
      outsider = TestDevice.new()
      entry = add_entry(ctx.account_id, outsider, n)

      assert_reply push(ctx.ch, "enrol_approve", %{"enrolment_id" => eid, "entry" => entry}),
                   :error,
                   %{code: code},
                   @timeout

      assert code in ["enrolment_mismatch", "device_log_invalid"]

      # A valid record for a different key than the one that redeemed.
      entry = add_entry(ctx.account_id, ctx.root, TestDevice.new())

      assert_reply push(ctx.ch, "enrol_approve", %{"enrolment_id" => eid, "entry" => entry}),
                   :error,
                   %{code: "enrolment_mismatch"},
                   @timeout

      # A tampered signature by the right signer.
      entry = add_entry(ctx.account_id, ctx.root, n)
      {:ok, sig} = Encoding.decode_b64(entry["signature"], 64)
      <<b, rest::binary>> = sig
      bad = %{entry | "signature" => Encoding.b64(<<Bitwise.bxor(b, 1), rest::binary>>)}

      assert_reply push(ctx.ch, "enrol_approve", %{"enrolment_id" => eid, "entry" => bad}),
                   :error,
                   %{code: "device_log_invalid"},
                   @timeout

      assert Devices.active_device(n.ed_pub) == nil
    end

    test "the add record must be signed by the approver, not another active device", ctx do
      other = TestDevice.new("Other")
      Fixtures.enrol(ctx.account_id, ctx.root, other)
      ticket = create_ticket(ctx)
      n = TestDevice.new()
      %{"enrolment_id" => eid} = redeem_with_code(n, ticket.code) |> json_response(200)

      # A valid record for the right device, signed by an active device that
      # did not create the ticket, sent by the creator.
      entry = add_entry(ctx.account_id, other, n)

      assert_reply push(ctx.ch, "enrol_approve", %{"enrolment_id" => eid, "entry" => entry}),
                   :error,
                   %{code: "enrolment_mismatch"},
                   @timeout

      assert Devices.active_device(n.ed_pub) == nil
    end

    test "approved, then revoked before the poll: nothing is delivered", ctx do
      ticket = create_ticket(ctx)
      n = TestDevice.new()

      %{"enrolment_id" => eid, "poll_secret" => ps} =
        redeem_with_code(n, ticket.code) |> json_response(200)

      entry = add_entry(ctx.account_id, ctx.root, n)

      assert_reply push(ctx.ch, "enrol_approve", %{"enrolment_id" => eid, "entry" => entry}),
                   :ok,
                   %{},
                   @timeout

      {:ok, _} = Devices.append(ctx.account_id, revoke_entry(ctx.account_id, ctx.root, n))

      conn = post_json("/api/v1/enrolments/poll", %{enrolment_id: eid, poll_secret: ps})
      assert %{"error" => %{"code" => "enrolment_expired"}} = json_response(conn, 410)
      # No live token was issued for the revoked device.
      refute ClaudetteRelay.Repo.exists?(
               from(t in ClaudetteRelay.Schemas.Token,
                 where: t.device_id == ^n.ed_pub and is_nil(t.revoked_at)
               )
             )
    end

    test "only the ticket's creator can approve, even with its own valid record", ctx do
      other = TestDevice.new("Other")
      other_tokens = Fixtures.enrol(ctx.account_id, ctx.root, other)
      other_ch = join_device(other, other_tokens)
      ticket = create_ticket(ctx)
      n = TestDevice.new()
      %{"enrolment_id" => eid} = redeem_with_code(n, ticket.code) |> json_response(200)

      assert_reply push(other_ch, "enrol_approve", %{
                     "enrolment_id" => eid,
                     "entry" => add_entry(ctx.account_id, other, n)
                   }),
                   :error,
                   %{code: "enrolment_mismatch"},
                   @timeout

      assert Devices.active_device(n.ed_pub) == nil
    end

    test "a device whose X25519 key is not bound by its Ed25519 key is refused", ctx do
      ticket = create_ticket(ctx)
      n = TestDevice.new()
      sent = String.replace(ticket.code, "-", "")
      body = redeem_body(n, %{code: sent}, Keys.sha256(sent))
      forged = Encoding.b64(TestDevice.binding_sig(TestDevice.new()))
      body = %{body | device: %{body.device | "binding_sig" => forged}}

      assert %{"error" => %{"code" => "signature_invalid"}} =
               post_json("/api/v1/enrolments/redeem", body) |> json_response(400)
    end

    test "deny: the new device polls denied", ctx do
      ticket = create_ticket(ctx)

      %{"enrolment_id" => eid, "poll_secret" => ps} =
        redeem_with_code(TestDevice.new(), ticket.code) |> json_response(200)

      assert_reply push(ctx.ch, "enrol_deny", %{"enrolment_id" => eid}), :ok, %{}, @timeout

      assert %{"status" => "denied"} =
               post_json("/api/v1/enrolments/poll", %{enrolment_id: eid, poll_secret: ps})
               |> json_response(200)
    end

    test "a wrong poll secret learns nothing", ctx do
      ticket = create_ticket(ctx)

      %{"enrolment_id" => eid} =
        redeem_with_code(TestDevice.new(), ticket.code) |> json_response(200)

      bad = Encoding.b64(:binary.copy(<<3>>, 32))

      assert json_response(
               post_json("/api/v1/enrolments/poll", %{enrolment_id: eid, poll_secret: bad}),
               410
             )
    end
  end

  describe "sign-in enrolment" do
    setup :with_approver

    setup ctx do
      second = TestDevice.new("F")
      second_tokens = Fixtures.enrol(ctx.account_id, ctx.root, second)
      second_ch = join_device(second, second_tokens)
      pre = Tokens.issue_pair(ctx.account_id, nil)
      %{second: second, second_ch: second_ch, pre: pre}
    end

    defp signin_body(ctx, dev) do
      {request, sig} = TestDevice.enrol_request(dev, Config.origin(), ctx.account_bin, <<0::256>>)
      %{device: TestDevice.device_json(dev), request: request, signature: sig}
    end

    test "a device of another account cannot approve it, even into its own log", ctx do
      n = TestDevice.new("New")

      %{"enrolment_id" => eid} =
        post_json("/api/v1/enrolments", signin_body(ctx, n), ctx.pre.access_token)
        |> json_response(200)

      stranger = Fixtures.account_with_root(TestDevice.new("Stranger"))
      ch = join_device(stranger.root, stranger.tokens)

      assert_reply push(ch, "enrol_approve", %{
                     "enrolment_id" => eid,
                     "entry" => add_entry(stranger.account_id, stranger.root, n)
                   }),
                   :error,
                   %{code: "enrolment_expired"},
                   @timeout

      assert Devices.active_device(n.ed_pub) == nil
    end

    test "goes to every active device; the first approval wins", ctx do
      n = TestDevice.new("New")

      %{"enrolment_id" => eid, "poll_secret" => ps} =
        post_json("/api/v1/enrolments", signin_body(ctx, n), ctx.pre.access_token)
        |> json_response(200)

      e_topic = "device:" <> ctx.root.device_id
      f_topic = "device:" <> ctx.second.device_id

      assert_receive %Broadcast{
                       topic: ^e_topic,
                       event: "enrol_request",
                       payload: %{via: "sign_in"}
                     },
                     @timeout

      assert_receive %Broadcast{
                       topic: ^f_topic,
                       event: "enrol_request",
                       payload: %{via: "sign_in"}
                     },
                     @timeout

      assert_reply push(ctx.second_ch, "enrol_approve", %{
                     "enrolment_id" => eid,
                     "entry" => add_entry(ctx.account_id, ctx.second, n)
                   }),
                   :ok,
                   %{},
                   @timeout

      assert_receive %Broadcast{
                       topic: ^e_topic,
                       event: "enrol_closed",
                       payload: %{reason: "approved_elsewhere"}
                     },
                     @timeout

      late = add_entry(ctx.account_id, ctx.root, TestDevice.new())

      assert_reply push(ctx.ch, "enrol_approve", %{"enrolment_id" => eid, "entry" => late}),
                   :error,
                   %{code: "enrolment_closed"},
                   @timeout

      # The pre-enrolment pair now belongs to the new device.
      assert {:ok, %{device_id: device_id}} = Tokens.authenticate_access(ctx.pre.access_token)
      assert device_id == n.ed_pub

      assert %{"status" => "approved"} =
               post_json("/api/v1/enrolments/poll", %{enrolment_id: eid, poll_secret: ps})
               |> json_response(200)
    end

    test "a copy of a device's request binds nobody else's tokens to it", ctx do
      n = TestDevice.new("New")
      body = signin_body(ctx, n)
      post = &post_json("/api/v1/enrolments", &1, &2.access_token)

      %{"enrolment_id" => first, "poll_secret" => ps} = json_response(post.(body, ctx.pre), 200)

      # Another active device was pushed it, and signs in with tokens of its own.
      mallory = Tokens.issue_pair(ctx.account_id, nil)
      assert json_response(post.(body, mallory), 400)["error"]["code"] == "invalid_request"

      # Nor once the first was denied and the device has heard so.
      assert_reply push(ctx.ch, "enrol_deny", %{"enrolment_id" => first}), :ok, _, @timeout
      poll = %{enrolment_id: first, poll_secret: ps}

      assert %{"status" => "denied"} =
               json_response(post_json("/api/v1/enrolments/poll", poll), 200)

      assert json_response(post.(body, mallory), 400)["error"]["code"] == "invalid_request"

      # The device asks again and is approved: its own tokens only.
      %{"enrolment_id" => again} = json_response(post.(signin_body_later(ctx, n), ctx.pre), 200)
      entry = add_entry(ctx.account_id, ctx.root, n)

      assert_reply push(ctx.ch, "enrol_approve", %{"enrolment_id" => again, "entry" => entry}),
                   :ok,
                   _,
                   @timeout

      assert {:ok, %{device_id: bound}} = Tokens.authenticate_access(ctx.pre.access_token)
      assert bound == n.ed_pub
      assert {:ok, %{device_id: nil}} = Tokens.authenticate_access(mallory.access_token)
      assert {:ok, %{device_id: nil}} = Tokens.refresh(mallory.refresh_token)
    end

    # The Rust client signs a request anew for every try.
    test "a device whose reply was lost signs a new request and gets in", ctx do
      n = TestDevice.new("New")
      body = signin_body(ctx, n)
      post = &post_json("/api/v1/enrolments", &1, ctx.pre.access_token)
      _lost = json_response(post.(body), 200)

      assert json_response(post.(body), 400)["error"]["code"] == "invalid_request"

      %{"enrolment_id" => id, "poll_secret" => ps} =
        json_response(post.(signin_body_later(ctx, n)), 200)

      entry = add_entry(ctx.account_id, ctx.root, n)

      assert_reply push(ctx.ch, "enrol_approve", %{"enrolment_id" => id, "entry" => entry}),
                   :ok,
                   _,
                   @timeout

      poll = %{enrolment_id: id, poll_secret: ps}

      assert %{"status" => "approved", "tokens" => %{}} =
               json_response(post_json("/api/v1/enrolments/poll", poll), 200)
    end

    # Signed a second later than `signin_body/2`: the time is in the request.
    defp signin_body_later(ctx, dev) do
      {request, sig} =
        TestDevice.enrol_request(
          dev,
          Config.origin(),
          ctx.account_bin,
          <<0::256>>,
          System.system_time(:millisecond) + 1_000
        )

      %{device: TestDevice.device_json(dev), request: request, signature: sig}
    end

    test "a request bound to another account is refused", ctx do
      n = TestDevice.new()

      {request, sig} =
        TestDevice.enrol_request(n, Config.origin(), bin(Ecto.UUID.generate()), <<0::256>>)

      body = %{device: TestDevice.device_json(n), request: request, signature: sig}

      assert %{"error" => %{"code" => "signature_invalid"}} =
               json_response(post_json("/api/v1/enrolments", body, ctx.pre.access_token), 400)
    end

    test "at most three open per account", ctx do
      for _ <- 1..3,
          do:
            json_response(
              post_json(
                "/api/v1/enrolments",
                signin_body(ctx, TestDevice.new()),
                ctx.pre.access_token
              ),
              200
            )

      assert json_response(
               post_json(
                 "/api/v1/enrolments",
                 signin_body(ctx, TestDevice.new()),
                 ctx.pre.access_token
               ),
               429
             )
    end
  end
end
