defmodule ClaudetteRelayWeb.PushTest do
  @moduledoc """
  Push registration and content-free wakes over Channels (PROTOCOL.md 13),
  through the test sender: nothing leaves the machine. One test per
  protection: what a wake carries, whom it reaches, how often, who may
  register, and that a revoked device's token is gone.
  """
  use ClaudetteRelay.RelayCase

  import ClaudetteRelay.ChannelHelpers
  import Ecto.Query, only: [from: 2]

  alias ClaudetteRelay.{Accounts, Devices, Push, Repo, Sweeper}
  alias ClaudetteRelay.Push.{Notifications, TestSender}
  alias ClaudetteRelay.Schemas.PushRegistration

  @timeout 2_000
  @apns_token String.duplicate("ab", 32)
  @fcm_token "fcm-token_0123456789:APA91b-abcdefghijklmnopqrstuvwxyz"
  @test_push %{
    adapter: :test,
    apns: %{topic: "dev.claudette.mobile"},
    fcm: %{project_id: "test"}
  }

  setup do
    features_on()
    put_env(:push, @test_push)
    TestSender.reset()

    host = Fixtures.account_with_root(TestDevice.new("Studio Mac"), "Sean")
    phone = TestDevice.new("Sean's iPhone", 2)
    phone_tokens = Fixtures.enrol(host.account_id, host.root, phone)

    Map.merge(host, %{
      host_ch: join_device(host.root, host.tokens),
      phone: phone,
      phone_tokens: phone_tokens
    })
  end

  ## Helpers

  defp ok!(ch, event, payload) do
    ref = push(ch, event, payload)
    assert_reply ref, :ok, response, @timeout
    response
  end

  defp error!(ch, event, payload) do
    ref = push(ch, event, payload)
    assert_reply ref, :error, %{code: code}, @timeout
    code
  end

  defp ctx_of(account, dev),
    do: %{account_id: account.account_id, account_bin: account.account_bin, device_id: dev.ed_pub}

  # Registers `dev` without leaving a channel open, so it stays offline.
  defp register_offline(account, dev, payload) do
    assert {:ok, %{}} = Push.register(ctx_of(account, dev), payload)
  end

  defp apns(token \\ @apns_token, env \\ "production"),
    do: %{"platform" => "apns", "token" => token, "environment" => env}

  defp fcm(token \\ @fcm_token), do: %{"platform" => "fcm", "token" => token}

  defp wake(ctx), do: ok!(ctx.host_ch, "push_wake", %{})

  # Wakes are sent from a task; wait until `count` have been recorded.
  defp deliveries(count) do
    eventually(fn -> length(TestSender.deliveries()) >= count end)
    # Anything more would have been sent by now.
    :timer.sleep(50)
    TestSender.deliveries()
  end

  defp no_deliveries do
    # The task that would send runs right after the reply.
    :timer.sleep(100)
    assert TestSender.deliveries() == []
  end

  describe "capability" do
    test "push is off without credentials, whatever the switch says" do
      put_env(:push, nil)
      doc = build_conn() |> get("/.well-known/claudette-relay") |> json_response(200)
      assert doc["features"]["push"] == false
      refute Map.has_key?(doc, "push")
    end

    test "push is on when switched on and configured, with its platforms" do
      doc = build_conn() |> get("/.well-known/claudette-relay") |> json_response(200)
      assert doc["features"]["push"] == true
      assert doc["push"] == %{"platforms" => ["apns", "fcm"]}

      put_env(:push, %{@test_push | fcm: nil})
      doc = build_conn() |> get("/.well-known/claudette-relay") |> json_response(200)
      assert doc["push"] == %{"platforms" => ["apns"]}
    end

    test "push is off when switched off, even with credentials" do
      put_env(:features, Map.put(Application.get_env(:claudette_relay, :features), :push, false))
      doc = build_conn() |> get("/.well-known/claudette-relay") |> json_response(200)
      assert doc["features"]["push"] == false
    end

    test "with push off, both events answer feature_disabled", ctx do
      put_env(:push, nil)
      phone_ch = join_device(ctx.phone, ctx.phone_tokens)
      assert error!(phone_ch, "push_register", apns()) == "feature_disabled"
      assert error!(ctx.host_ch, "push_wake", %{}) == "feature_disabled"
    end
  end

  describe "push_register" do
    test "stores, replaces and removes the caller's own token", ctx do
      phone_ch = join_device(ctx.phone, ctx.phone_tokens)

      assert ok!(phone_ch, "push_register", apns(@apns_token, "sandbox")) == %{}
      reg = Push.registration(ctx.phone.ed_pub)
      assert {reg.platform, reg.token, reg.environment} == {"apns", @apns_token, "sandbox"}
      assert reg.account_id == ctx.account_id

      assert ok!(phone_ch, "push_register", fcm()) == %{}
      reg = Push.registration(ctx.phone.ed_pub)
      assert {reg.platform, reg.token, reg.environment} == {"fcm", @fcm_token, nil}

      assert ok!(phone_ch, "push_register", %{"platform" => nil}) == %{}
      assert Push.registration(ctx.phone.ed_pub) == nil
    end

    test "registers only the socket's own device, whatever the payload names", ctx do
      phone_ch = join_device(ctx.phone, ctx.phone_tokens)
      payload = Map.put(apns(), "device_id", ctx.root.device_id)

      assert ok!(phone_ch, "push_register", payload) == %{}
      assert Push.registration(ctx.phone.ed_pub)
      assert Push.registration(ctx.root.ed_pub) == nil
    end

    test "a device that is not active cannot register", ctx do
      ok!(ctx.host_ch, "device_log_append", %{
        "entry" => Fixtures.revoke_entry(ctx.account_id, ctx.root, ctx.phone)
      })

      assert Push.register(ctx_of(ctx, ctx.phone), apns()) == {:error, :device_revoked}
      assert Push.registration(ctx.phone.ed_pub) == nil
    end

    test "a device of another account cannot register under this one", ctx do
      other = Fixtures.account_with_root(TestDevice.new("Kim's Mac"), "Kim")
      forged = %{ctx_of(ctx, ctx.phone) | account_id: other.account_id}
      assert Push.register(forged, apns()) == {:error, :device_revoked}
    end

    test "rejects malformed registrations", ctx do
      phone_ch = join_device(ctx.phone, ctx.phone_tokens)

      for payload <- [
            %{},
            %{"platform" => "webpush", "token" => @apns_token},
            %{"platform" => "apns"},
            %{"platform" => "apns", "token" => 42},
            apns("short"),
            apns(@apns_token <> " spaces"),
            apns(String.duplicate("a", 4097)),
            apns(@apns_token, "staging")
          ] do
        assert error!(phone_ch, "push_register", payload) == "invalid_request", inspect(payload)
      end
    end

    test "a platform the operator did not configure is feature_disabled", ctx do
      put_env(:push, %{@test_push | fcm: nil})
      phone_ch = join_device(ctx.phone, ctx.phone_tokens)
      assert error!(phone_ch, "push_register", fcm()) == "feature_disabled"
      assert ok!(phone_ch, "push_register", apns()) == %{}
    end

    test "a token registered by another device moves to the new one", ctx do
      tablet = TestDevice.new("iPad", 2)
      Fixtures.enrol(ctx.account_id, ctx.root, tablet)
      register_offline(ctx, ctx.phone, apns())
      register_offline(ctx, tablet, apns())

      assert Push.registration(ctx.phone.ed_pub) == nil
      assert Push.registration(tablet.ed_pub).token == @apns_token
    end

    test "a token held by an active device of another account is not taken over", ctx do
      kim = Fixtures.account_with_root(TestDevice.new("Kim's Mac"), "Kim")
      kim_phone = TestDevice.new("Kim's iPhone", 2)
      Fixtures.enrol(kim.account_id, kim.root, kim_phone)
      register_offline(kim, kim_phone, apns())

      # Only that phone knows its token; another account presenting it does
      # not get the phone's wakes.
      assert Push.register(ctx_of(ctx, ctx.phone), apns()) == {:error, :unauthorized}
      phone_ch = join_device(ctx.phone, ctx.phone_tokens)
      assert error!(phone_ch, "push_register", apns()) == "unauthorized"
      assert Push.registration(kim_phone.ed_pub).token == @apns_token
      assert Push.registration(ctx.phone.ed_pub) == nil

      # Once the holder is no longer active, the token is free.
      Repo.update_all(
        from(d in ClaudetteRelay.Schemas.Device, where: d.device_id == ^kim_phone.ed_pub),
        set: [revoked_at: DateTime.utc_now()]
      )

      assert ok!(phone_ch, "push_register", apns()) == %{}
      assert Push.registration(kim_phone.ed_pub) == nil
      assert Push.registration(ctx.phone.ed_pub).token == @apns_token
    end

    test "an account has a bounded number of devices with wake-ups", ctx do
      put_env(:push_max_registrations_per_account, 2)
      tablet = TestDevice.new("iPad", 2)
      watch = TestDevice.new("Second iPhone", 2)
      Fixtures.enrol(ctx.account_id, ctx.root, tablet)
      Fixtures.enrol(ctx.account_id, ctx.root, watch)

      register_offline(ctx, ctx.phone, apns())
      register_offline(ctx, tablet, fcm())

      assert Push.register(ctx_of(ctx, watch), apns(String.duplicate("cd", 32))) ==
               {:error, :too_many_push_registrations}

      # Replacing a device's own token is not a new device.
      register_offline(ctx, tablet, fcm(@fcm_token <> "x"))
      # Removing one frees its place.
      register_offline(ctx, ctx.phone, %{"platform" => nil})
      register_offline(ctx, watch, apns(String.duplicate("cd", 32)))
      assert Push.max_registrations_per_account() == 2
    end

    test "the default cap is 10 devices per account" do
      assert Push.max_registrations_per_account() == 10
    end

    test "is rate limited per device", ctx do
      put_keyword(:rate_limits, push_register_device: {2, 3_600})
      phone_ch = join_device(ctx.phone, ctx.phone_tokens)
      ok!(phone_ch, "push_register", apns())
      ok!(phone_ch, "push_register", apns())
      assert error!(phone_ch, "push_register", apns()) == "rate_limited"
    end
  end

  describe "revocation" do
    test "revoking a device deletes its token", ctx do
      register_offline(ctx, ctx.phone, apns())

      ok!(ctx.host_ch, "device_log_append", %{
        "entry" => Fixtures.revoke_entry(ctx.account_id, ctx.root, ctx.phone)
      })

      assert Push.registration(ctx.phone.ed_pub) == nil
    end

    test "recovering the account deletes every device's token", ctx do
      register_offline(ctx, ctx.phone, apns())
      register_offline(ctx, ctx.root, fcm())
      {:ok, _} = Accounts.recover(ctx.account_id)
      assert Repo.aggregate(PushRegistration, :count) == 0
    end

    test "Devices.revoked/2 deletes the tokens it is given and no others", ctx do
      register_offline(ctx, ctx.phone, apns())
      register_offline(ctx, ctx.root, fcm())
      Devices.revoked(ctx.account_id, [ctx.phone.ed_pub])
      assert Push.registration(ctx.phone.ed_pub) == nil
      assert Push.registration(ctx.root.ed_pub)
    end

    test "the sweeper drops tokens of devices that are no longer active", ctx do
      register_offline(ctx, ctx.phone, apns())

      # As if the revoke's delete had been missed: mark the device revoked only.
      Repo.update_all(
        from(d in ClaudetteRelay.Schemas.Device, where: d.device_id == ^ctx.phone.ed_pub),
        set: [revoked_at: DateTime.utc_now()]
      )

      assert %{"push_registrations" => 1} = Sweeper.sweep()
      assert Push.registration(ctx.phone.ed_pub) == nil
    end
  end

  describe "push_wake: the payload" do
    test "an APNs wake is a background push carrying only content-available", ctx do
      register_offline(ctx, ctx.phone, apns())
      assert wake(ctx) == %{}

      assert [delivery] = deliveries(1)
      assert delivery.token == @apns_token
      assert delivery.body == ~s({"aps":{"content-available":1}})
      assert Jason.decode!(delivery.body) == Notifications.apns_payload()

      headers = Map.new(delivery.headers)
      assert headers["apns-push-type"] == "background"
      assert headers["apns-priority"] == "5"
      assert headers["apns-topic"] == "dev.claudette.mobile"
      assert headers["apns-collapse-id"] == "wake"

      assert Map.keys(headers) |> Enum.sort() ==
               ~w(apns-collapse-id apns-expiration apns-priority apns-push-type apns-topic content-length)

      refute_identifiers(ctx, delivery)
    end

    test "an FCM wake is a data message carrying only the wake marker", ctx do
      register_offline(ctx, ctx.phone, fcm())
      wake(ctx)

      assert [delivery] = deliveries(1)
      assert %{"message" => message} = Jason.decode!(delivery.body)
      assert Map.keys(message) |> Enum.sort() == ["android", "data", "token"]
      assert message["token"] == @fcm_token
      assert message["data"] == %{"t" => "wake"}

      assert message["android"] == %{
               "priority" => "high",
               "ttl" => "300s",
               "collapse_key" => "wake"
             }

      refute_identifiers(ctx, delivery)
    end

    # Nothing in a push may name the device, the account, the host or a
    # session (13.2): search the whole wire form for each.
    defp refute_identifiers(ctx, delivery) do
      wire = delivery.body <> inspect(delivery.headers)

      for id <- [
            ctx.account_id,
            ctx.phone.device_id,
            ctx.root.device_id,
            Encoding.b64(ctx.account_bin),
            ctx.phone.name,
            ctx.root.name,
            "Sean"
          ] do
        refute String.contains?(wire, id), "the push carries #{id}"
      end
    end
  end

  describe "push_wake: whom it reaches" do
    test "wakes the account's other offline registered devices", ctx do
      tablet = TestDevice.new("iPad", 2)
      Fixtures.enrol(ctx.account_id, ctx.root, tablet)
      register_offline(ctx, ctx.phone, apns())
      register_offline(ctx, tablet, fcm())
      wake(ctx)

      assert deliveries(2) |> Enum.map(& &1.token) |> Enum.sort() ==
               Enum.sort([@apns_token, @fcm_token])
    end

    test "never the device that asked", ctx do
      register_offline(ctx, ctx.root, apns())
      wake(ctx)
      no_deliveries()
      # Not only because it is online: offline, it is still never its own
      # target, while another device's wake would reach it.
      Process.unlink(ctx.host_ch.channel_pid)
      assert_reply leave(ctx.host_ch), :ok, %{}, @timeout
      eventually(fn -> ClaudetteRelay.Realtime.DeviceRegistry.pids(ctx.root.ed_pub) == [] end)
      assert Push.wake_targets(ctx.account_id, ctx.root.ed_pub) == []
      assert [%{device_id: root}] = Push.wake_targets(ctx.account_id, ctx.phone.ed_pub)
      assert root == ctx.root.ed_pub
    end

    test "not a device that is online", ctx do
      phone_ch = join_device(ctx.phone, ctx.phone_tokens)
      ok!(phone_ch, "push_register", apns())
      wake(ctx)
      no_deliveries()
    end

    test "not a device that is no longer active, even if its token was left behind", ctx do
      register_offline(ctx, ctx.phone, apns())

      Repo.update_all(
        from(d in ClaudetteRelay.Schemas.Device, where: d.device_id == ^ctx.phone.ed_pub),
        set: [revoked_at: DateTime.utc_now()]
      )

      assert Push.registration(ctx.phone.ed_pub)
      wake(ctx)
      no_deliveries()
    end

    test "not a device of an archived log epoch", ctx do
      register_offline(ctx, ctx.phone, apns())

      Repo.update_all(from(a in ClaudetteRelay.Schemas.Account, where: a.id == ^ctx.account_id),
        inc: [log_epoch: 1]
      )

      # The waking device is in the new epoch, or its own event is refused.
      Repo.update_all(
        from(d in ClaudetteRelay.Schemas.Device, where: d.device_id == ^ctx.root.ed_pub),
        inc: [epoch: 1]
      )

      assert Push.registration(ctx.phone.ed_pub)
      wake(ctx)
      no_deliveries()
    end

    test "never another account's device", ctx do
      kim = Fixtures.account_with_root(TestDevice.new("Kim's Mac"), "Kim")
      kim_phone = TestDevice.new("Kim's Pixel", 2)
      Fixtures.enrol(kim.account_id, kim.root, kim_phone)
      register_offline(kim, kim_phone, fcm())

      wake(ctx)
      no_deliveries()
    end

    test "never a teammate's device, even one shared with a team both are in", ctx do
      kim = Fixtures.account_with_root(TestDevice.new("Kim's Mac"), "Kim")
      kim_ch = join_device(kim.root, kim.tokens)
      kim_phone = TestDevice.new("Kim's Pixel", 2)
      Fixtures.enrol(kim.account_id, kim.root, kim_phone)

      team_id = ok!(ctx.host_ch, "team_create", %{"name" => "Platform"}).team_id

      {id, secret, record, sig} =
        TestDevice.team_invite(ctx.root, bin(team_id), ctx.account_bin, [])

      ok!(ctx.host_ch, "team_invite_create", %{
        "team_id" => team_id,
        "invite" => record,
        "signature" => sig
      })

      ok!(kim_ch, "team_invite_redeem", %{
        "invite_id" => Encoding.bin_to_uuid(id),
        "secret" => Encoding.b64(secret)
      })

      ok!(kim_ch, "team_share_device", %{"team_id" => team_id, "shared" => true})
      register_offline(kim, kim_phone, fcm())
      register_offline(kim, kim.root, apns())
      # Kim's Mac is online through its channel; close it so only the
      # account boundary can keep it from being woken.
      Process.unlink(kim_ch.channel_pid)
      assert_reply leave(kim_ch), :ok, %{}, @timeout
      eventually(fn -> ClaudetteRelay.Realtime.DeviceRegistry.pids(kim.root.ed_pub) == [] end)

      wake(ctx)
      no_deliveries()
      # And the other way round.
      register_offline(ctx, ctx.phone, apns(String.duplicate("cd", 32)))

      assert Push.wake_targets(kim.account_id, kim.root.ed_pub) |> Enum.map(& &1.device_id) ==
               [kim_phone.ed_pub]
    end
  end

  describe "push_wake: limits" do
    test "a device is woken at most once per window", ctx do
      # A window longer than the test, so a window boundary cannot split it.
      put_keyword(:rate_limits, push_wake_device: {1, 3_600})
      register_offline(ctx, ctx.phone, apns())
      wake(ctx)
      wake(ctx)
      wake(ctx)
      assert length(deliveries(1)) == 1
    end

    test "an account may ask for a limited number of wakes", ctx do
      put_keyword(:rate_limits, push_wake_account: {2, 3_600})
      wake(ctx)
      wake(ctx)
      assert error!(ctx.host_ch, "push_wake", %{}) == "rate_limited"
    end

    test "the per-device limit does not hold back the account's other devices", ctx do
      put_keyword(:rate_limits, push_wake_device: {1, 3_600})
      tablet = TestDevice.new("iPad", 2)
      Fixtures.enrol(ctx.account_id, ctx.root, tablet)
      register_offline(ctx, ctx.phone, apns())
      wake(ctx)
      deliveries(1)
      register_offline(ctx, tablet, fcm())
      wake(ctx)
      assert deliveries(2) |> Enum.map(& &1.token) == [@apns_token, @fcm_token]
    end
  end

  describe "push_wake: dead tokens" do
    test "a token the platform reports unregistered is deleted", ctx do
      register_offline(ctx, ctx.phone, apns())
      TestSender.respond_with(@apns_token, :unregistered)
      wake(ctx)
      deliveries(1)
      eventually(fn -> Push.registration(ctx.phone.ed_pub) == nil end)
    end

    test "any other failure keeps the token", ctx do
      register_offline(ctx, ctx.phone, apns())
      TestSender.respond_with(@apns_token, :too_many_requests)
      wake(ctx)
      deliveries(1)
      :timer.sleep(50)
      assert Push.registration(ctx.phone.ed_pub)
    end
  end

  describe "dev deliveries endpoint" do
    test "lists the test sender's deliveries", ctx do
      register_offline(ctx, ctx.phone, apns())
      wake(ctx)
      deliveries(1)

      assert %{"deliveries" => [d]} =
               build_conn() |> get("/dev/push/deliveries") |> json_response(200)

      assert d["platform"] == "apns"
      assert d["body"] == ~s({"aps":{"content-available":1}})
      assert d["headers"]["apns-push-type"] == "background"
    end

    test "is not found unless push runs on the test adapter" do
      put_env(:push, %{@test_push | adapter: :pigeon})
      assert build_conn() |> get("/dev/push/deliveries") |> json_response(404)
    end
  end
end
