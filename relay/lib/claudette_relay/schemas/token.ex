defmodule ClaudetteRelay.Schemas.Token do
  @moduledoc "An access or refresh token, stored as SHA-256 only (PROTOCOL.md 5.1)."
  use Ecto.Schema

  @primary_key {:id, :binary_id, autogenerate: false}
  @timestamps_opts [type: :utc_datetime_usec, updated_at: false]
  schema "tokens" do
    field :token_hash, :binary, redact: true
    field :kind, :string
    field :account_id, :binary_id
    field :device_id, :binary
    field :family_id, :binary_id
    field :expires_at, :utc_datetime_usec
    field :used_at, :utc_datetime_usec
    field :revoked_at, :utc_datetime_usec
    timestamps()
  end
end
