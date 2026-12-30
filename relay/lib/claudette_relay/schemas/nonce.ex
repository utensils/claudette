defmodule ClaudetteRelay.Schemas.Nonce do
  @moduledoc "A single-use server nonce for socket auth (7.2) or token operations (5.4)."
  use Ecto.Schema

  @primary_key {:id, :binary_id, autogenerate: false}
  @timestamps_opts [type: :utc_datetime_usec, updated_at: false]
  schema "nonces" do
    field :purpose, :string
    field :nonce_hash, :binary, redact: true
    field :account_id, :binary_id
    field :device_id, :binary
    field :token_id, :binary_id
    field :expires_at, :utc_datetime_usec
    timestamps()
  end
end
