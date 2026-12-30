defmodule ClaudetteRelayWeb.HealthController do
  use ClaudetteRelayWeb, :controller

  alias Ecto.Adapters.SQL

  # Healthy means the app is up and can reach Postgres. The response carries
  # no version or configuration detail; the capability document does that.
  def show(conn, _params) do
    case SQL.query(ClaudetteRelay.Repo, "SELECT 1", []) do
      {:ok, _} ->
        json(conn, %{status: "ok"})

      {:error, _} ->
        conn
        |> put_status(:service_unavailable)
        |> json(%{status: "unavailable"})
    end
  end
end
