defmodule ClaudetteRelay.Schemas.LogEntry do
  @moduledoc "One signed device log entry (PROTOCOL.md 6.2), as received."
  use Ecto.Schema

  @primary_key false
  @timestamps_opts [type: :utc_datetime_usec, updated_at: false]
  schema "device_log_entries" do
    field :account_id, :binary_id
    field :epoch, :integer
    field :seq, :integer
    field :record, :binary
    field :signature, :binary
    field :entry_hash, :binary
    timestamps()
  end
end
