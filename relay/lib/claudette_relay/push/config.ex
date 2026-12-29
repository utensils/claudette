defmodule ClaudetteRelay.Push.Config do
  @moduledoc """
  The operator's push configuration (`config :claudette_relay, :push`),
  read on every call so tests can change it.

      %{
        adapter: :pigeon | :test,
        apns: %{key: pem, key_identifier: "ABC1234567", team_id: "DEF1234567", topic: "bundle.id"} | nil,
        fcm: %{service_account: %{...}, project_id: "project"} | nil
      }

  `nil` (the default) means push is not configured, so it is reported off
  whatever `RELAY_FEATURE_PUSH` says. `config/runtime.exs` builds this from
  the environment (see relay/README.md). The `:test` adapter needs no
  credentials and never touches the network.
  """

  @doc "The whole configuration, or nil."
  def get, do: Application.get_env(:claudette_relay, :push)

  @doc "Whether at least one platform is configured."
  def configured?, do: platforms() != []

  @doc "The platforms the relay can deliver to: `\"apns\"` and/or `\"fcm\"`."
  def platforms do
    case get() do
      %{} = config ->
        for {key, name} <- [apns: "apns", fcm: "fcm"], is_map(config[key]), do: name

      _ ->
        []
    end
  end

  @doc "The sender module for the configured adapter."
  def sender do
    case get() do
      %{adapter: :test} -> ClaudetteRelay.Push.TestSender
      _ -> ClaudetteRelay.Push.PigeonSender
    end
  end

  @doc "The APNs topic (the app's bundle id)."
  def apns_topic, do: get_in(get() || %{}, [:apns, :topic])

  @doc """
  Fragments of the configured credentials that must never reach a log:
  every line of the APNs key and of the FCM private key, and the FCM
  private key id. Used by `ClaudetteRelay.Push.LogRedaction`.
  """
  def secret_fragments(config \\ get()) do
    case config do
      %{} ->
        apns = pem_lines(get_in(config, [:apns, :key]))
        sa = get_in(config, [:fcm, :service_account]) || %{}
        fcm = pem_lines(sa["private_key"]) ++ List.wrap(sa["private_key_id"])
        Enum.filter(apns ++ fcm, &(is_binary(&1) and byte_size(&1) >= 12))

      _ ->
        []
    end
  end

  defp pem_lines(pem) when is_binary(pem) do
    pem
    |> String.split(~r/\r?\n/, trim: true)
    |> Enum.map(&String.trim/1)
    |> Enum.reject(&String.starts_with?(&1, "-----"))
  end

  defp pem_lines(_), do: []
end
