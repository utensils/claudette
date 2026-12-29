defmodule ClaudetteRelay.PushCredentialsTest do
  @moduledoc """
  The operator's push credentials are checked at boot, before Pigeon sees
  them, and a bad one stops the boot with a message that holds no part of
  it (`Push.ApnsKey`, config/runtime.exs). Keys are generated here; none
  exists in the repo.
  """
  use ExUnit.Case, async: false

  import ExUnit.CaptureIO
  import ExUnit.CaptureLog

  alias ClaudetteRelay.Push.{ApnsKey, PigeonSender}

  @runtime Path.expand("../../config/runtime.exs", __DIR__)
  @push_env ~w(
    RELAY_PUSH_ADAPTER RELAY_APNS_KEY_FILE RELAY_APNS_KEY_BASE64 RELAY_APNS_KEY_ID
    RELAY_APNS_TEAM_ID RELAY_APNS_TOPIC RELAY_FCM_SERVICE_ACCOUNT_FILE
    RELAY_FCM_SERVICE_ACCOUNT_BASE64 RELAY_FCM_PROJECT_ID
  )

  setup do
    saved = Map.new(@push_env, &{&1, System.get_env(&1)})
    Enum.each(@push_env, &System.delete_env/1)

    on_exit(fn ->
      for {name, value} <- saved,
          do: if(value, do: System.put_env(name, value), else: System.delete_env(name))
    end)
  end

  ## Keys

  defp ec_key(curve), do: :public_key.generate_key({:namedCurve, curve})

  # Apple's .p8 form: PKCS#8 "PRIVATE KEY".
  defp p8(key \\ ec_key(:secp256r1)) do
    der = :public_key.der_encode(:PrivateKeyInfo, key)
    :public_key.pem_encode([{:PrivateKeyInfo, der, :not_encrypted}])
  end

  # SEC1 "EC PRIVATE KEY", as `openssl ecparam -genkey -noout` writes it.
  defp sec1(key) do
    :public_key.pem_encode([:public_key.pem_entry_encode(:ECPrivateKey, key)])
  end

  # `openssl ecparam -genkey` without `-noout`: EC PARAMETERS, then the key.
  defp with_parameters(key) do
    params = :public_key.der_encode(:EcpkParameters, {:namedCurve, {1, 2, 840, 10045, 3, 1, 7}})
    :public_key.pem_encode([{:EcpkParameters, params, :not_encrypted}]) <> sec1(key)
  end

  defp with_certificate(pem) do
    pem <>
      :public_key.pem_encode([{:Certificate, :crypto.strong_rand_bytes(300), :not_encrypted}])
  end

  defp rsa do
    key = :public_key.generate_key({:rsa, 2048, 65_537})
    :public_key.pem_encode([:public_key.pem_entry_encode(:RSAPrivateKey, key)])
  end

  # Every base64 line of the PEM text, and the raw private scalar and DER
  # bytes as Elixir would print them: none may appear in a message or output.
  defp fragments(pem) do
    lines =
      pem
      |> String.split("\n", trim: true)
      |> Enum.reject(&String.starts_with?(&1, "-----"))

    # The first bytes of each DER block as a crash report prints them
    # (Elixir `<<48, 129, ...` or Erlang `<<48,129,...`).
    ders =
      for {_, der, _} <- :public_key.pem_decode(pem),
          bytes = der |> :binary.bin_to_list() |> Enum.take(12) |> Enum.map(&to_string/1),
          sep <- [", ", ","],
          do: Enum.join(bytes, sep)

    Enum.filter(lines ++ ders, &(byte_size(&1) >= 12))
  end

  defp assert_clean(text, pem) do
    for fragment <- fragments(pem),
        do:
          refute(
            String.contains?(text, fragment),
            "key material in: #{String.slice(text, 0, 80)}"
          )
  end

  describe "ApnsKey.validate/1" do
    test "accepts Apple's .p8 (PKCS#8) and the SEC1 form, as one canonical block" do
      pem = p8()
      assert {:ok, ^pem} = ApnsKey.validate(pem)

      key = ec_key(:secp256r1)
      assert {:ok, canonical} = ApnsKey.validate(sec1(key))
      assert [{:ECPrivateKey, _, :not_encrypted}] = :public_key.pem_decode(canonical)
      # Windows line endings and surrounding blank lines are fine.
      assert {:ok, _} = ApnsKey.validate("\r\n" <> String.replace(pem, "\n", "\r\n"))
    end

    test "refuses each bad key with a message that holds none of it" do
      key = ec_key(:secp256r1)

      cases = [
        {with_parameters(key), "more than one PEM block"},
        {with_certificate(p8(key)), "more than one PEM block"},
        {rsa(), "not an EC private key"},
        {p8(ec_key(:secp384r1)), "not on the P-256 curve"},
        {sec1(ec_key(:secp256k1)), "not on the P-256 curve"},
        {"not a key at all", "not a PEM private key"},
        {"-----BEGIN PRIVATE KEY-----\nAAAAAAAAAAAAAAAAAAAAAAAA\n-----END PRIVATE KEY-----\n",
         "could not be read"},
        {"", "not a PEM private key"}
      ]

      for {pem, expected} <- cases do
        assert {:error, message} = ApnsKey.validate(pem), expected
        assert message =~ expected
        assert_clean(message, pem)
      end

      assert {:error, _} = ApnsKey.validate(nil)
    end

    test "the dispatchers are never started with a key that failed the check" do
      # Defensive: a configuration set in code, not through runtime.exs.
      bad = with_parameters(ec_key(:secp256r1))
      config = %{apns: %{key: bad, key_identifier: "ABC1234567", team_id: "DEF1234567"}}

      error = assert_raise RuntimeError, fn -> PigeonSender.child_specs(config) end
      assert error.message =~ "more than one PEM block"
      assert_clean(Exception.format(:error, error, []), bad)

      good = p8()
      specs = PigeonSender.child_specs(%{config | apns: %{config.apns | key: good}})
      assert length(specs) == 2
    end
  end

  ## Boot (config/runtime.exs as the release runs it)

  defp boot(env) do
    Enum.each(env, fn {name, value} -> System.put_env(name, value) end)
    Config.Reader.read!(@runtime, env: :dev, target: :host)
  end

  defp apns_env(pem) do
    %{
      "RELAY_APNS_KEY_BASE64" => Base.encode64(pem),
      "RELAY_APNS_KEY_ID" => "ABC1234567",
      "RELAY_APNS_TEAM_ID" => "DEF1234567",
      "RELAY_APNS_TOPIC" => "dev.claudette.mobile"
    }
  end

  defp failed_boot(env, pem) do
    parent = self()

    stderr =
      capture_io(:stderr, fn ->
        log =
          capture_log(fn ->
            error = catch_error(boot(env))
            send(parent, {:boot_error, error})
          end)

        send(parent, {:boot_log, log})
      end)

    assert_received {:boot_error, error}
    assert_received {:boot_log, log}
    if pem, do: assert_clean(Exception.format(:error, error, []) <> log <> stderr, pem)
    Exception.message(error)
  end

  test "a bad APNs key stops the boot with a value-free message, before Pigeon sees it" do
    key = ec_key(:secp256r1)

    for {pem, expected} <- [
          {with_parameters(key), "more than one PEM block"},
          {with_certificate(p8(key)), "more than one PEM block"},
          {rsa(), "not an EC private key"},
          {p8(ec_key(:secp384r1)), "not on the P-256 curve"},
          {"garbage", "not a PEM private key"}
        ] do
      assert failed_boot(apns_env(pem), pem) =~ expected
    end
  end

  test "a good APNs key boots, and Pigeon gets it as one block" do
    good = p8()
    config = boot(apns_env(good))
    push = config[:claudette_relay][:push]
    assert push.adapter == :pigeon
    assert push.apns.key == good
    assert push.fcm == nil
  end

  test "a half-configured platform stops the boot, naming what is missing" do
    assert failed_boot(Map.delete(apns_env(p8()), "RELAY_APNS_TEAM_ID"), nil) =~
             "APNs is partly configured; also set RELAY_APNS_TEAM_ID"

    Enum.each(@push_env, &System.delete_env/1)

    assert failed_boot(%{"RELAY_FCM_PROJECT_ID" => "example"}, nil) =~
             "FCM is partly configured; also set RELAY_FCM_SERVICE_ACCOUNT_FILE"
  end

  test "empty values count as unset" do
    env = Map.new(apns_env(p8()), fn {name, _} -> {name, ""} end)
    config = boot(Map.put(env, "RELAY_FCM_PROJECT_ID", " "))
    assert config[:claudette_relay][:push] == nil
  end

  test "the test adapter reads no credentials" do
    config = boot(%{"RELAY_PUSH_ADAPTER" => "test", "RELAY_APNS_KEY_ID" => "ABC1234567"})
    assert config[:claudette_relay][:push].adapter == :test
  end
end
