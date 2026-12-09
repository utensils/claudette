defmodule ClaudetteRelay.Capabilities do
  @moduledoc """
  Builds the capability document served at `GET /.well-known/claudette-relay`.

  Clients read it before anything else and hide what the relay lacks, so a
  feature is reported `true` only when the operator switched it on **and**
  this build implements it. Switching on a feature the code does not have yet
  reports `false`. The document shape is defined in `relay/PROTOCOL.md`.
  """

  @protocol "claudette-relay"
  @versions [1]

  @features [:pipe, :direct_wss, :iroh, :push, :teams, :oidc, :invite_codes]

  # Features this build implements. Add a feature here in the same change
  # that implements it.
  @implemented MapSet.new([])

  @limit_keys [
    :pipe_max_bytes,
    :pipe_max_seconds,
    :pipe_frame_max_bytes,
    :account_daily_pipe_bytes
  ]

  @doc "Every feature name the protocol defines, in document order."
  def features, do: @features

  @doc "The capability document as a map, ready to encode as JSON."
  def document do
    %{
      protocol: @protocol,
      versions: @versions,
      server_version: server_version(),
      features: feature_flags(),
      limits: limits()
    }
  end

  @doc "Whether `feature` is both switched on and implemented."
  def enabled?(feature) when feature in @features do
    MapSet.member?(@implemented, feature) and switched_on?(feature)
  end

  defp feature_flags, do: Map.new(@features, &{&1, enabled?(&1)})

  defp switched_on?(feature) do
    :claudette_relay
    |> Application.get_env(:features, %{})
    |> Map.get(feature, false)
  end

  defp limits do
    configured = Application.get_env(:claudette_relay, :limits, %{})
    Map.new(@limit_keys, &{&1, Map.fetch!(configured, &1)})
  end

  defp server_version do
    :claudette_relay |> Application.spec(:vsn) |> to_string()
  end
end
