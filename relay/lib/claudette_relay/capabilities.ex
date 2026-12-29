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

  @features [:pipe, :direct_wss, :iroh, :push, :teams, :oidc, :invite_codes, :mailbox, :pages]

  # Features this build implements. Add a feature here in the same change
  # that implements it. `direct_wss` is advisory (PROTOCOL.md 3.2): the relay
  # never sees candidates, so implementing it means only reporting the
  # operator's choice.
  @implemented MapSet.new([
                 :pipe,
                 :direct_wss,
                 :push,
                 :teams,
                 :oidc,
                 :invite_codes,
                 :mailbox,
                 :pages
               ])

  @limit_keys [
    :pipe_max_bytes,
    :pipe_max_seconds,
    :pipe_frame_max_bytes,
    :account_daily_pipe_bytes,
    :mailbox_item_max_bytes,
    :mailbox_max_recipients,
    :mailbox_max_expiry_seconds,
    :mailbox_account_stored_bytes,
    :mailbox_pending_per_device,
    :page_max_bytes,
    :page_max_expiry_seconds,
    :account_live_pages,
    :account_page_bytes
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
    |> put_oidc()
    |> put_push()
    |> put_pages()
  end

  # 22.2: where pages are served.
  defp put_pages(doc) do
    if enabled?(:pages),
      do: Map.put(doc, :pages, %{content_origin: ClaudetteRelay.Pages.ContentHost.origin()}),
      else: doc
  end

  # 3.1, 13: the platforms this relay can deliver to.
  defp put_push(doc) do
    if enabled?(:push),
      do: Map.put(doc, :push, %{platforms: ClaudetteRelay.Push.Config.platforms()}),
      else: doc
  end

  # 3.1: a feature with settings gains an object of the same name.
  defp put_oidc(doc) do
    if enabled?(:oidc) do
      Map.put(doc, :oidc, %{display_name: ClaudetteRelay.Config.oidc()[:display_name] || "SSO"})
    else
      doc
    end
  end

  @doc "Whether `feature` is both switched on and implemented."
  def enabled?(:oidc),
    do:
      MapSet.member?(@implemented, :oidc) and switched_on?(:oidc) and
        ClaudetteRelay.Oidc.configured?()

  # Push needs operator credentials (APNs and/or FCM): without them it is
  # off, whatever RELAY_FEATURE_PUSH says.
  def enabled?(:push),
    do:
      MapSet.member?(@implemented, :push) and switched_on?(:push) and
        ClaudetteRelay.Push.Config.configured?()

  # Pages needs a content host on another host than the relay's (22.2).
  def enabled?(:pages),
    do:
      MapSet.member?(@implemented, :pages) and switched_on?(:pages) and
        ClaudetteRelay.Pages.ContentHost.valid?()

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
