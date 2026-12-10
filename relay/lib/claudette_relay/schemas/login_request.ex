defmodule ClaudetteRelay.Schemas.LoginRequest do
  @moduledoc "An OIDC sign-in in progress (PROTOCOL.md 5.3)."
  use Ecto.Schema

  @primary_key {:id, :binary_id, autogenerate: false}
  @timestamps_opts [type: :utc_datetime_usec]
  schema "login_requests" do
    field :poll_secret_hash, :binary, redact: true
    field :device_name, :string
    field :user_code, :string
    field :status, :string
    field :state_hash, :binary, redact: true
    field :csrf_hash, :binary, redact: true
    field :oidc_nonce, :string, redact: true
    field :code_verifier, :string, redact: true
    field :oidc_iss, :string
    field :oidc_sub, :string
    field :oidc_name, :string
    field :account_id, :binary_id
    field :account_created, :boolean, default: false
    field :last_polled_at, :utc_datetime_usec
    field :expires_at, :utc_datetime_usec
    timestamps()
  end
end
