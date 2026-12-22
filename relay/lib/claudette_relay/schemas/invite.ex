defmodule ClaudetteRelay.Schemas.Invite do
  @moduledoc "An operator-created invite or recovery code (PROTOCOL.md 5.2). Only its hash is stored."
  use Ecto.Schema

  @primary_key {:id, :binary_id, autogenerate: false}
  @timestamps_opts [type: :utc_datetime_usec, updated_at: false]
  schema "invites" do
    field :code_hash, :binary, redact: true
    field :uses_left, :integer
    field :expires_at, :utc_datetime_usec
    field :recover_account_id, :binary_id
    timestamps()
  end
end
