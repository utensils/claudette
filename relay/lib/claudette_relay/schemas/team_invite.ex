defmodule ClaudetteRelay.Schemas.TeamInvite do
  @moduledoc """
  A team invite (PROTOCOL.md 12.3): the inviter's signed record, and either a
  target account or the SHA-256 of a link secret.
  """
  use Ecto.Schema

  @primary_key {:id, :binary_id, autogenerate: false}
  schema "team_invites" do
    field :team_id, :binary_id
    field :inviter_account_id, :binary_id
    field :inviter_device_id, :binary
    field :target_account_id, :binary_id
    field :secret_hash, :binary
    field :record, :binary
    field :signature, :binary
    field :expires_at, :utc_datetime_usec
    field :used_at, :utc_datetime_usec
    field :used_by_account_id, :binary_id
    field :declined_at, :utc_datetime_usec
    field :inserted_at, :utc_datetime_usec
  end
end
