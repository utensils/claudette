defmodule ClaudetteRelay.Schemas.PageReport do
  @moduledoc "A stored report about a page (PROTOCOL.md 22.6)."
  use Ecto.Schema

  @timestamps_opts [type: :utc_datetime_usec, updated_at: false]
  schema "page_reports" do
    field :page_id, :binary
    field :seq, :integer
    field :reason, :string
    field :details, :string
    timestamps()
  end
end
