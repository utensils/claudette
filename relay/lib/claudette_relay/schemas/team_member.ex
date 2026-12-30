defmodule ClaudetteRelay.Schemas.TeamMember do
  @moduledoc "An account's membership of a team (PROTOCOL.md 12.1)."
  use Ecto.Schema

  @primary_key false
  schema "team_members" do
    field :team_id, :binary_id, primary_key: true
    field :account_id, :binary_id, primary_key: true
    field :joined_at, :utc_datetime_usec
  end
end
