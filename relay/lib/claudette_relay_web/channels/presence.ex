defmodule ClaudetteRelayWeb.Presence do
  @moduledoc "Own-device presence on `user:<account_id>` (PROTOCOL.md 7.5)."
  use Phoenix.Presence, otp_app: :claudette_relay, pubsub_server: ClaudetteRelay.PubSub
end
