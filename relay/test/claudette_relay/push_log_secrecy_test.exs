defmodule ClaudetteRelay.PushLogSecrecyTest do
  @moduledoc """
  Push credentials never reach the logs (relay/AGENTS.md). Uses a key
  generated for the test (no real credential exists anywhere in the repo) and
  a real Pigeon APNs dispatcher pointed at a closed local port, so nothing
  leaves the machine.
  """
  use ExUnit.Case, async: false

  import ExUnit.CaptureLog

  alias ClaudetteRelay.Push.{Config, LogRedaction}

  require Logger

  setup do
    pem = generated_p8()
    sa_pem = generated_p8()

    config = %{
      adapter: :pigeon,
      apns: %{key: pem, key_identifier: "ABC1234567", team_id: "DEF1234567", topic: "t.example"},
      fcm: %{
        service_account: %{
          "private_key" => sa_pem,
          "private_key_id" => "0123456789abcdef0123456789abcdef01234567",
          "client_email" => "relay@example.iam.gserviceaccount.com"
        },
        project_id: "example"
      }
    }

    fragments = Config.secret_fragments(config)
    LogRedaction.install(fragments)
    on_exit(&LogRedaction.uninstall/0)

    previous = Logger.level()
    Logger.configure(level: :debug)
    on_exit(fn -> Logger.configure(level: previous) end)

    %{pem: pem, sa_pem: sa_pem, config: config, fragments: fragments}
  end

  # An EC P-256 private key in PKCS#8 PEM, the form of Apple's .p8 files.
  defp generated_p8 do
    key = :public_key.generate_key({:namedCurve, :secp256r1})
    der = :public_key.der_encode(:PrivateKeyInfo, key)
    :public_key.pem_encode([{:PrivateKeyInfo, der, :not_encrypted}])
  end

  defp assert_clean(log, fragments) do
    assert fragments != []

    for fragment <- fragments do
      refute String.contains?(log, fragment), "the log contains a credential fragment"
    end
  end

  test "the fragments cover every line of both keys and the key id", ctx do
    lines = fn pem ->
      pem |> String.split("\n", trim: true) |> Enum.reject(&String.starts_with?(&1, "-----"))
    end

    for line <- lines.(ctx.pem) ++ lines.(ctx.sa_pem), do: assert(line in ctx.fragments)
    assert "0123456789abcdef0123456789abcdef01234567" in ctx.fragments
    assert Config.secret_fragments(nil) == []
  end

  test "a log line that quotes the configuration is withheld", ctx do
    log =
      capture_log([level: :debug], fn ->
        Logger.error("push config: #{inspect(ctx.config)}")
        Logger.warning(ctx.pem)
        :logger.info("~p", [ctx.config.fcm])
      end)

    assert_clean(log, ctx.fragments)
    assert log =~ LogRedaction.withheld()
  end

  test "a crash report whose state holds the key is withheld", ctx do
    log =
      capture_log([level: :debug], fn ->
        {:ok, pid} = Agent.start(fn -> ctx.config end)
        ref = Process.monitor(pid)
        Agent.cast(pid, fn _state -> raise "boom" end)
        assert_receive {:DOWN, ^ref, :process, ^pid, _}
        # Let the logger handle the report.
        Logger.flush()
        :timer.sleep(50)
      end)

    assert_clean(log, ctx.fragments)
  end

  test "a supervisor report about a child started with the key is withheld", ctx do
    log =
      capture_log([level: :debug], fn ->
        spec = %{
          id: :push_child,
          start: {__MODULE__, :failing_start, [ctx.config.apns]},
          restart: :temporary
        }

        {:ok, sup} = Supervisor.start_link([], strategy: :one_for_one)
        assert {:error, _} = Supervisor.start_child(sup, spec)
        Supervisor.stop(sup)
        Logger.flush()
        :timer.sleep(50)
      end)

    assert_clean(log, ctx.fragments)
  end

  def failing_start(_apns_config), do: {:error, :no_network_in_tests}

  test "a real Pigeon APNs dispatcher that cannot connect, and then crashes, logs no key", ctx do
    port = closed_port()

    log =
      capture_log([level: :debug], fn ->
        {:ok, sup} =
          Pigeon.Dispatcher.start_link(
            adapter: Pigeon.APNS,
            key: ctx.pem,
            key_identifier: "ABC1234567",
            team_id: "DEF1234567",
            uri: "127.0.0.1",
            port: port,
            pool_size: 1
          )

        n = ClaudetteRelay.Push.Notifications.apns(String.duplicate("ab", 32), "t.example")
        response = Pigeon.push(sup, n, timeout: 1_000).response
        assert response in [:not_connected, :timeout]

        # Kill the worker so OTP writes a crash report with its state.
        [{_, worker, _, _}] = Supervisor.which_children(sup)
        Process.exit(worker, :boom)
        :timer.sleep(100)
        Supervisor.stop(sup)
        Logger.flush()
        :timer.sleep(50)
      end)

    assert_clean(log, ctx.fragments)
  end

  test "without the filter the same report would have leaked (the test can fail)", ctx do
    LogRedaction.uninstall()

    log =
      capture_log([level: :debug], fn ->
        Logger.error("push config: #{inspect(ctx.config)}")
      end)

    assert Enum.any?(ctx.fragments, &String.contains?(log, &1))
  end

  defp closed_port do
    {:ok, socket} = :gen_tcp.listen(0, ip: {127, 0, 0, 1})
    {:ok, port} = :inet.port(socket)
    :ok = :gen_tcp.close(socket)
    port
  end
end
