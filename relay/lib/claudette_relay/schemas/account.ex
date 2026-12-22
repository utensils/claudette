defmodule ClaudetteRelay.Schemas.Account do
  @moduledoc "An account (PROTOCOL.md 5.1)."
  use Ecto.Schema

  @primary_key {:id, :binary_id, autogenerate: false}
  @timestamps_opts [type: :utc_datetime_usec]
  schema "accounts" do
    field :display_name, :string
    field :oidc_iss, :string
    field :oidc_sub, :string
    field :log_epoch, :integer, default: 0
    timestamps()
  end
end
