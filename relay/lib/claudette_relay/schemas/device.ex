defmodule ClaudetteRelay.Schemas.Device do
  @moduledoc """
  A device's state, derived from verified log entries only. Active means
  `revoked_seq` and `revoked_at` are nil and `epoch` is the account's current
  log epoch.
  """
  use Ecto.Schema

  @primary_key {:device_id, :binary, autogenerate: false}
  @timestamps_opts [type: :utc_datetime_usec]
  schema "devices" do
    field :account_id, :binary_id
    field :epoch, :integer
    field :x25519_pub, :binary
    field :binding_sig, :binary
    field :device_kind, :integer
    field :name, :string
    field :added_seq, :integer
    field :revoked_seq, :integer
    field :revoked_at, :utc_datetime_usec
    timestamps()
  end
end
