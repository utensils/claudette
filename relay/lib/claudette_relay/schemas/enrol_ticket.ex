defmodule ClaudetteRelay.Schemas.EnrolTicket do
  @moduledoc "An enrolment ticket (PROTOCOL.md 6.4). Code and secret are stored as hashes."
  use Ecto.Schema

  @primary_key {:id, :binary_id, autogenerate: false}
  @timestamps_opts [type: :utc_datetime_usec, updated_at: false]
  schema "enrol_tickets" do
    field :account_id, :binary_id
    field :creator_device_id, :binary
    field :kind, :string
    field :code_hash, :binary, redact: true
    field :secret_hash, :binary, redact: true
    field :expires_at, :utc_datetime_usec
    field :consumed_at, :utc_datetime_usec
    field :revoked_at, :utc_datetime_usec
    timestamps()
  end
end
