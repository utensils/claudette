defmodule ClaudetteRelay.Schemas.MailboxDelivery do
  @moduledoc """
  One recipient device that has not yet acknowledged one mailbox item
  (PROTOCOL.md 21.1), with that device's 80-byte key wrap and how many times
  it has fetched the item.
  """
  use Ecto.Schema

  @primary_key false
  schema "mailbox_deliveries" do
    field :item_id, :binary_id, primary_key: true
    field :device_id, :binary, primary_key: true
    field :wrap, :binary
    field :fetch_count, :integer, default: 0
  end
end
