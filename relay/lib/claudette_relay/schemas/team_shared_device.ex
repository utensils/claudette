defmodule ClaudetteRelay.Schemas.TeamSharedDevice do
  @moduledoc "A device its owner shows to a team (PROTOCOL.md 12.1). The default is none."
  use Ecto.Schema

  @primary_key false
  schema "team_shared_devices" do
    field :team_id, :binary_id, primary_key: true
    field :device_id, :binary, primary_key: true
    field :account_id, :binary_id
    field :inserted_at, :utc_datetime_usec
  end
end
