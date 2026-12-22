defmodule ClaudetteRelay.Schemas.MailboxItem do
  @moduledoc """
  A stored mailbox item (PROTOCOL.md 21): the signed header and signature,
  with the body ciphertext in mailbox storage under `storage_key`. `id` is the
  client's `item_id`; `created_at` and `expires_at` are the header's signed
  milliseconds.
  """
  use Ecto.Schema

  @primary_key {:id, :binary_id, autogenerate: false}
  schema "mailbox_items" do
    field :sender_account_id, :binary_id
    field :sender_device_id, :binary
    field :header, :binary
    field :signature, :binary
    field :header_hash, :binary
    field :created_at, :integer
    field :expires_at, :integer
    field :padded_size, :integer
    field :recipients, :integer
    field :storage_key, :string
    field :inserted_at, :utc_datetime_usec
  end
end
