defmodule ClaudetteRelay.Schemas.Team do
  @moduledoc "A team (PROTOCOL.md 12.1): a name and who may rename it and remove members."
  use Ecto.Schema

  @primary_key {:id, :binary_id, autogenerate: false}
  @timestamps_opts [type: :utc_datetime_usec]
  schema "teams" do
    field :name, :string
    field :created_by_account_id, :binary_id
    field :owner_account_id, :binary_id
    timestamps()
  end
end
