defmodule ClaudetteRelay.Repo do
  use Ecto.Repo,
    otp_app: :claudette_relay,
    adapter: Ecto.Adapters.Postgres
end
