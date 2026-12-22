defmodule ClaudetteRelayWeb.Plugs.Feature do
  @moduledoc """
  `404 feature_disabled` (PROTOCOL.md 3.2) for every route of a feature that
  is off, before authentication, so a request without a token gets the same
  answer.
  """

  @behaviour Plug

  alias ClaudetteRelay.Capabilities
  alias ClaudetteRelayWeb.Errors

  @impl true
  def init(feature) when is_atom(feature), do: feature

  @impl true
  def call(conn, feature) do
    if Capabilities.enabled?(feature), do: conn, else: Errors.send_error(conn, :feature_disabled)
  end
end
