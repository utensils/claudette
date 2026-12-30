defmodule ClaudetteRelay.Schemas.RecentConnect do
  @moduledoc "A delivered connect offer and, if accepted, when (PROTOCOL.md 6.6)."
  use Ecto.Schema

  @primary_key {:id, :binary_id, autogenerate: false}
  schema "recent_connects" do
    field :request_id, :binary_id
    field :guest_account_id, :binary_id
    field :guest_device_id, :binary
    field :host_account_id, :binary_id
    field :host_device_id, :binary
    field :offered_at, :utc_datetime_usec
    field :accepted_at, :utc_datetime_usec
  end
end
