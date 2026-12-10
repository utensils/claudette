defmodule ClaudetteRelay.Schemas.Enrolment do
  @moduledoc "A pending enrolment request (PROTOCOL.md 6.4)."
  use Ecto.Schema

  @primary_key {:id, :binary_id, autogenerate: false}
  @timestamps_opts [type: :utc_datetime_usec]
  schema "enrolments" do
    field :account_id, :binary_id
    field :via, :string
    field :ticket_id, :binary_id
    field :approver_device_id, :binary
    field :pre_token_family_id, :binary_id
    field :device_id, :binary
    field :x25519_pub, :binary
    field :binding_sig, :binary
    field :device_kind, :integer
    field :name, :string
    field :request, :binary
    field :signature, :binary
    field :poll_secret_hash, :binary, redact: true
    field :status, :string
    field :expires_at, :utc_datetime_usec
    timestamps()
  end
end
