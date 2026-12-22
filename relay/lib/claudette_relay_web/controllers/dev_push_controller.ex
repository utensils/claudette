defmodule ClaudetteRelayWeb.DevPushController do
  @moduledoc """
  Development only (`dev_routes`): the wakes the push test sender recorded,
  so the end-to-end harness can check what a phone would have received.
  404 unless push runs on the test adapter.
  """

  use ClaudetteRelayWeb, :controller

  alias ClaudetteRelay.Push.{Config, TestSender}
  alias ClaudetteRelayWeb.Errors

  def index(conn, _params) do
    if Config.sender() == TestSender and Process.whereis(TestSender) do
      deliveries =
        Enum.map(TestSender.deliveries(), fn d ->
          %{
            platform: d.platform,
            token: d.token,
            environment: d.environment,
            headers: Map.new(d.headers),
            body: d.body
          }
        end)

      json(conn, %{deliveries: deliveries})
    else
      Errors.send_error(conn, :not_found)
    end
  end
end
