defmodule ClaudetteRelay.Schemas.Page do
  @moduledoc """
  A published page (PROTOCOL.md 22). `content` is not loaded by default:
  only the content host's document and blob paths read it.
  """
  use Ecto.Schema

  @primary_key {:page_id, :binary, autogenerate: false}
  @timestamps_opts [type: :utc_datetime_usec]
  schema "pages" do
    field :account_id, :binary_id
    field :mode, :integer
    field :state, :string
    field :revision, :integer
    field :expires_at, :utc_datetime_usec
    field :device_id, :binary
    field :content, :binary, load_in_query: false
    field :content_size, :integer, default: 0
    field :publish_op_hash, :binary
    field :reports_total, :integer, default: 0
    field :reports_spam, :integer, default: 0
    field :reports_phishing, :integer, default: 0
    field :reports_malware, :integer, default: 0
    field :reports_illegal, :integer, default: 0
    field :reports_abuse, :integer, default: 0
    field :reports_other, :integer, default: 0
    field :reports_capped, :boolean, default: false
    timestamps()
  end
end
