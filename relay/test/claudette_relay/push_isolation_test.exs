defmodule ClaudetteRelay.PushIsolationTest do
  @moduledoc """
  A failing push provider cannot take the relay down (`Push.Supervisor`,
  `PigeonSender.push/2`). Runs the real Pigeon FCM dispatcher and Goth,
  with an OAuth client that always fails (no network) and makes Goth crash
  every 100 ms, under a burst of wakes.
  """
  use ClaudetteRelay.RelayCase

  import ClaudetteRelay.ChannelHelpers
  import ExUnit.CaptureLog

  alias ClaudetteRelay.Push
  alias ClaudetteRelay.Push.PigeonSender

  @devices 10
  @wakes 6

  setup do
    features_on()
    put_keyword(:rate_limits, push_wake_device: {1_000, 60}, push_wake_account: {1_000, 60})

    rsa = :public_key.generate_key({:rsa, 2048, 65_537})
    pem = :public_key.pem_encode([:public_key.pem_entry_encode(:RSAPrivateKey, rsa)])

    config = %{
      adapter: :pigeon,
      apns: nil,
      fcm: %{
        service_account: %{
          "type" => "service_account",
          "private_key" => pem,
          "client_email" => "relay@example.iam.gserviceaccount.com"
        },
        project_id: "example",
        goth_options: [
          http_client: fn _request -> {:error, %RuntimeError{message: "no network in tests"}} end,
          # Goth gives up and crashes after two failures, again and again,
          # about five times a second: more than a default supervisor's
          # 3 in 5 s within this test, yet a stalled CI machine would need
          # some 20 s here to reach Push.Supervisor's 100 a minute.
          max_retries: 2,
          retry_delay: fn _ -> 100 end
        ]
      }
    }

    put_env(:push, config)

    # As at boot: the filter for these credentials (Application.start/2).
    Push.LogRedaction.install(Push.Config.secret_fragments(config))
    on_exit(&Push.LogRedaction.uninstall/0)

    host = Fixtures.account_with_root(TestDevice.new("Studio Mac"), "Sean")

    for n <- 1..@devices do
      dev = TestDevice.new("Phone #{n}", 2)
      Fixtures.enrol(host.account_id, host.root, dev)
      ctx = %{account_id: host.account_id, account_bin: host.account_bin, device_id: dev.ed_pub}
      token = "fcm-token_#{n}_0123456789:APA91b-abcdefghijklmnop"
      assert {:ok, %{}} = Push.register(ctx, %{"platform" => "fcm", "token" => token})
    end

    Map.merge(host, %{host_ch: join_device(host.root, host.tokens), config: config})
  end

  # Starts the real FCM sender's children under Push.Supervisor, as boot
  # would with these credentials; stops them when `fun` returns.
  defp with_failing_fcm(config, fun) do
    ids =
      for spec <- PigeonSender.child_specs(config) do
        {:ok, _} = Supervisor.start_child(Push.Supervisor, spec)
        Supervisor.child_spec(spec, []).id
      end

    try do
      fun.()
    after
      if Process.whereis(Push.Supervisor) do
        for id <- ids do
          _ = Supervisor.terminate_child(Push.Supervisor, id)
          _ = Supervisor.delete_child(Push.Supervisor, id)
        end
      end
    end
  end

  defp drained do
    eventually(fn -> Task.Supervisor.children(ClaudetteRelay.Push.Tasks) == [] end, 5_000)
  end

  test "an FCM auth outage under a burst of wakes leaves the relay and its channels up", ctx do
    top = Process.whereis(ClaudetteRelay.Supervisor)
    push_sup = Process.whereis(Push.Supervisor)
    endpoint = Process.whereis(ClaudetteRelayWeb.Endpoint)

    log =
      capture_log(fn ->
        with_failing_fcm(ctx.config, fn ->
          for _ <- 1..@wakes do
            ref = push(ctx.host_ch, "push_wake", %{})
            assert_reply ref, :ok, %{}, 2_000
            :timer.sleep(100)
          end

          drained()

          # Nothing above the push supervisor noticed, and the host's
          # channel still answers.
          assert Process.whereis(ClaudetteRelay.Supervisor) == top
          assert Process.whereis(Push.Supervisor) == push_sup
          assert Process.whereis(ClaudetteRelayWeb.Endpoint) == endpoint
          assert Process.alive?(ctx.host_ch.channel_pid)
          ref = push(ctx.host_ch, "push_wake", %{})
          assert_reply ref, :ok, %{}, 2_000
          drained()
        end)

        Logger.flush()
      end)

    # Every wake was answered by the sender as an auth failure, not by a
    # crash or a timeout in Pigeon's worker.
    failures = Regex.scan(~r/push wake not delivered \(fcm\): (:\w+)/, log)
    assert length(failures) == @devices * (@wakes + 1)
    assert Enum.uniq(for [_, reason] <- failures, do: reason) == [":auth"]

    # Goth did crash meanwhile, more often than a default supervisor allows
    # (the test is not vacuous), and its reports were withheld.
    withheld = Regex.scan(~r/log entry withheld: it may contain push credentials/, log)
    assert length(withheld) > 3
  end

  test "the senders sit under their own temporary supervisor" do
    assert {Push.Supervisor, pid, :supervisor, _} =
             ClaudetteRelay.Supervisor
             |> Supervisor.which_children()
             |> List.keyfind(Push.Supervisor, 0)

    assert is_pid(pid)

    assert %{restart: :temporary, type: :supervisor} =
             Supervisor.child_spec({Push.Supervisor, []}, [])

    # With real credentials (this test's config), every sender child goes
    # under Push.Supervisor and none beside it.
    specs = Push.child_specs()
    assert [{Push.Supervisor, senders}] = Enum.filter(specs, &match?({Push.Supervisor, _}, &1))
    assert length(senders) == 2
    top_ids = Enum.map(specs, &Supervisor.child_spec(&1, []).id)
    refute Enum.any?(top_ids, &(&1 in [Goth, ClaudetteRelay.Push.FCM]))
  end
end
