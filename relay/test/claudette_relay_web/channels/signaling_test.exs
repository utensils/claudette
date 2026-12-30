defmodule ClaudetteRelayWeb.SignalingTest do
  @moduledoc "Connect signalling over `device:<id>` (PROTOCOL.md 8.2 to 8.5)."
  use ClaudetteRelay.RelayCase

  @timeout 5_000

  import ClaudetteRelay.ChannelHelpers

  alias ClaudetteRelay.{Pipe, Repo}
  alias ClaudetteRelay.Schemas.RecentConnect
  alias Phoenix.Socket.Broadcast

  @origin "https://relay.example.com"

  setup do
    features_on()
    ctx = Fixtures.account_with_root(TestDevice.new("Host"))
    guest = TestDevice.new("Guest")
    guest_tokens = Fixtures.enrol(ctx.account_id, ctx.root, guest)
    host_ch = join_device(ctx.root, ctx.tokens)
    guest_ch = join_device(guest, guest_tokens)
    ref = push(host_ch, "presence_update", %{"connectable" => true})
    assert_reply ref, :ok, %{}, @timeout

    Map.merge(ctx, %{
      host: ctx.root,
      guest: guest,
      guest_tokens: guest_tokens,
      host_ch: host_ch,
      guest_ch: guest_ch
    })
  end

  defp request(ctx, opts) do
    {id, request, sig} =
      TestDevice.connect_request(ctx.guest, ctx.host, @origin, ctx.account_bin, opts)

    payload = %{"to_device_id" => ctx.host.device_id, "request" => request, "signature" => sig}
    {Encoding.bin_to_uuid(id), id, payload}
  end

  defp send_request(ctx, opts \\ []) do
    {uuid, id, payload} = request(ctx, opts)
    ref = push(ctx.guest_ch, "connect_request", payload)
    {uuid, id, ref}
  end

  defp respond(ctx, id_bin, opts \\ []) do
    {response, sig} = TestDevice.connect_response(ctx.host, ctx.guest, @origin, id_bin, opts)

    push(ctx.host_ch, "connect_response", %{
      "request_id" => Encoding.bin_to_uuid(id_bin),
      "response" => response,
      "signature" => sig
    })
  end

  defp topic(dev), do: "device:" <> dev.device_id

  test "request, offer, accept, answer and one pipe ticket for each side", ctx do
    {uuid, id, ref} = send_request(ctx)
    assert_reply ref, :ok, %{request_id: ^uuid}, @timeout

    host_topic = topic(ctx.host)

    assert_receive %Broadcast{topic: ^host_topic, event: "connect_offer", payload: offer},
                   @timeout

    assert offer.guest.account_id == ctx.account_id
    assert offer.guest.display_name == "Sean"
    assert offer.guest.head.seq == 1

    ref = respond(ctx, id)
    assert_reply ref, :ok, %{}, @timeout

    guest_topic = topic(ctx.guest)

    assert_receive %Broadcast{
                     topic: ^guest_topic,
                     event: "connect_answer",
                     payload: %{request_id: ^uuid}
                   },
                   @timeout

    assert_receive %Broadcast{topic: ^guest_topic, event: "pipe_ready", payload: g}, @timeout
    assert_receive %Broadcast{topic: ^host_topic, event: "pipe_ready", payload: h}, @timeout

    assert g.role == "initiator" and h.role == "responder"
    assert g.pipe_id == h.pipe_id
    assert g.ticket != h.ticket
    assert g.url == "wss://relay.example.com/pipe/v1"
    assert g.expires_in == 60
    assert Pipe.active_count(ctx.account_id) == 1
    assert %RecentConnect{accepted_at: %DateTime{}} = Repo.get_by(RecentConnect, request_id: uuid)
  end

  test "a second answer to the same request is refused: exactly one pipe", ctx do
    {_uuid, id, ref} = send_request(ctx)
    assert_reply ref, :ok, %{}, @timeout
    assert_reply respond(ctx, id), :ok, %{}, @timeout
    assert_reply respond(ctx, id), :error, %{code: "invalid_request"}, @timeout
    assert Pipe.active_count(ctx.account_id) == 1
  end

  test "a request id is used once, even after its request is over", ctx do
    {_uuid, id, ref} = send_request(ctx)
    assert_reply ref, :ok, %{}, @timeout
    assert_reply respond(ctx, id), :ok, %{}, @timeout

    # The same id again (a replayed request, freshly signed): refused, and the
    # channel survives.
    {_, _, payload} = request(ctx, request_id: id)

    assert_reply push(ctx.guest_ch, "connect_request", payload),
                 :error,
                 %{
                   code: "invalid_request"
                 },
                 @timeout

    assert Process.alive?(ctx.guest_ch.channel_pid)
  end

  test "a refused request leaves no record that would grant log access", ctx do
    assert_reply push(ctx.host_ch, "presence_update", %{"connectable" => false}),
                 :ok,
                 %{},
                 @timeout

    {uuid, _id, ref} = send_request(ctx)
    assert_reply ref, :error, %{code: "device_offline"}, @timeout
    assert Repo.get_by(RecentConnect, request_id: uuid) == nil
  end

  test "a deny is forwarded and opens no pipe", ctx do
    {uuid, id, ref} = send_request(ctx)
    assert_reply ref, :ok, %{}, @timeout
    assert_reply respond(ctx, id, decision: :deny, deny_reason: 3), :ok, %{}, @timeout

    guest_topic = topic(ctx.guest)

    assert_receive %Broadcast{
                     topic: ^guest_topic,
                     event: "connect_answer",
                     payload: %{request_id: ^uuid}
                   },
                   @timeout

    refute_receive %Broadcast{event: "pipe_ready"}, 100
    assert Pipe.active_count(ctx.account_id) == 0
  end

  test "an answer must come from the host the request named", ctx do
    {_uuid, id, ref} = send_request(ctx)
    assert_reply ref, :ok, %{}, @timeout

    # The guest signs a response claiming to be the host: its socket is not
    # the host, so the relay refuses it.
    {response, sig} =
      TestDevice.connect_response(ctx.host, ctx.guest, @origin, id, signer: ctx.guest)

    ref =
      push(ctx.guest_ch, "connect_response", %{
        "request_id" => Encoding.bin_to_uuid(id),
        "response" => response,
        "signature" => sig
      })

    assert_reply ref, :error, %{code: "invalid_request"}, @timeout

    # The host's socket with a signature by someone else.
    ref = respond(ctx, id, signer: ctx.guest)
    assert_reply ref, :error, %{code: "signature_invalid"}, @timeout
  end

  test "a request with a bad signature is refused", ctx do
    {_uuid, _id, payload} = request(ctx, signer: TestDevice.new())

    assert_reply push(ctx.guest_ch, "connect_request", payload),
                 :error,
                 %{
                   code: "signature_invalid"
                 },
                 @timeout
  end

  test "a request must name the socket's own device and account", ctx do
    # The guest signs a request that claims the host is the guest.
    {_id, req, sig} =
      TestDevice.connect_request(ctx.host, ctx.guest, @origin, ctx.account_bin, signer: ctx.guest)

    payload = %{"to_device_id" => ctx.guest.device_id, "request" => req, "signature" => sig}

    assert_reply push(ctx.guest_ch, "connect_request", payload),
                 :error,
                 %{
                   code: "invalid_request"
                 },
                 @timeout
  end

  test "a request signed for another relay is refused", ctx do
    {_id, req, sig} =
      TestDevice.connect_request(
        ctx.guest,
        ctx.host,
        "https://other.example.com",
        ctx.account_bin
      )

    payload = %{"to_device_id" => ctx.host.device_id, "request" => req, "signature" => sig}

    assert_reply push(ctx.guest_ch, "connect_request", payload),
                 :error,
                 %{
                   code: "invalid_request"
                 },
                 @timeout
  end

  test "an offline or non-connectable host is device_offline", ctx do
    assert_reply push(ctx.host_ch, "presence_update", %{"connectable" => false}),
                 :ok,
                 %{},
                 @timeout

    {_uuid, _id, ref} = send_request(ctx)
    assert_reply ref, :error, %{code: "device_offline"}, @timeout
  end

  test "a device of another account is not reachable in phase 1", ctx do
    other = Fixtures.account_with_root(TestDevice.new("Other host"), "Kim")
    join_device(other.root, other.tokens)
    {_id, req, sig} = TestDevice.connect_request(ctx.guest, other.root, @origin, ctx.account_bin)
    payload = %{"to_device_id" => other.root.device_id, "request" => req, "signature" => sig}

    assert_reply push(ctx.guest_ch, "connect_request", payload),
                 :error,
                 %{code: "not_reachable"},
                 @timeout
  end

  test "the host gets connect_cancelled when the guest cancels", ctx do
    {uuid, _id, ref} = send_request(ctx)
    assert_reply ref, :ok, %{}, @timeout
    assert_reply push(ctx.guest_ch, "connect_cancel", %{"request_id" => uuid}), :ok, %{}, @timeout

    host_topic = topic(ctx.host)

    assert_receive %Broadcast{
                     topic: ^host_topic,
                     event: "connect_cancelled",
                     payload: %{reason: "guest_cancelled"}
                   },
                   @timeout
  end

  test "an unanswered request times out on both sides", ctx do
    put_keyword(:timeouts, connect_answer_ms: 50)
    {uuid, _id, ref} = send_request(ctx)
    assert_reply ref, :ok, %{}, @timeout

    for dev <- [ctx.guest, ctx.host] do
      t = topic(dev)

      assert_receive %Broadcast{
                       topic: ^t,
                       event: "connect_cancelled",
                       payload: %{request_id: ^uuid, reason: "timeout"}
                     },
                     @timeout
    end
  end

  test "a guest that goes offline cancels the request for the host", ctx do
    {_uuid, _id, ref} = send_request(ctx)
    assert_reply ref, :ok, %{}, @timeout
    Process.unlink(ctx.guest_ch.channel_pid)
    close(ctx.guest_ch)

    host_topic = topic(ctx.host)

    assert_receive %Broadcast{
                     topic: ^host_topic,
                     event: "connect_cancelled",
                     payload: %{reason: "peer_offline"}
                   },
                   @timeout
  end

  test "pending requests are limited per guest device", ctx do
    put_keyword(:policy, pending_per_guest_device: 1)
    {_, _, ref} = send_request(ctx)
    assert_reply ref, :ok, %{}, @timeout
    {_, _, ref} = send_request(ctx)
    assert_reply ref, :error, %{code: "too_many_pending"}, @timeout
  end

  test "concurrent pipes are limited per guest account", ctx do
    put_keyword(:policy, account_max_pipes: 1)
    {_, id, ref} = send_request(ctx)
    assert_reply ref, :ok, %{}, @timeout
    assert_reply respond(ctx, id), :ok, %{}, @timeout
    {_, _, ref} = send_request(ctx)
    assert_reply ref, :error, %{code: "too_many_pipes"}, @timeout
  end

  test "an account over its daily quota gets quota_exceeded", ctx do
    ClaudetteRelay.Pipe.Quota.add(
      ctx.account_id,
      ClaudetteRelay.Config.limit(:account_daily_pipe_bytes)
    )

    {_, _, ref} = send_request(ctx)
    assert_reply ref, :error, %{code: "quota_exceeded"}, @timeout
  end

  test "connect requests are rate limited per device", ctx do
    put_keyword(:rate_limits, connect_request_device: {1, 60})
    {_, _, ref} = send_request(ctx)
    assert_reply ref, :ok, %{}, @timeout
    {_, _, ref} = send_request(ctx)
    assert_reply ref, :error, %{code: "rate_limited", retry_after: retry}, @timeout
    assert retry > 0
  end

  test "with the pipe feature off, nobody can connect", ctx do
    put_env(:features, %{
      Map.new(ClaudetteRelay.Capabilities.features(), &{&1, true})
      | pipe: false
    })

    {_, _, ref} = send_request(ctx)
    assert_reply ref, :error, %{code: "feature_disabled"}, @timeout
  end
end
