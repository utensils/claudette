defmodule ClaudetteRelay.Schemas.PushRegistration do
  @moduledoc """
  A device's platform push token (PROTOCOL.md 13.1). One per device, written
  only by that device. The token is redacted from `inspect/1`, so a crash
  report never prints it.
  """
  use Ecto.Schema

  @primary_key {:device_id, :binary, autogenerate: false}
  @timestamps_opts [type: :utc_datetime_usec]
  schema "push_registrations" do
    field :account_id, :binary_id
    field :platform, :string
    field :token, :string, redact: true
    field :token_hash, :binary, redact: true
    field :environment, :string
    timestamps()
  end
end
