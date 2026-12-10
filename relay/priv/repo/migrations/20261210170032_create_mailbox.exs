defmodule ClaudetteRelay.Repo.Migrations.CreateMailbox do
  use Ecto.Migration

  # Phase 3 mailbox (relay/PROTOCOL.md section 21). An item is one sealed
  # document version: the relay keeps its signed header, the signature and
  # one 80-byte key wrap per recipient here, and the body ciphertext in the
  # mailbox storage (ClaudetteRelay.Mailbox.Storage) under `storage_key`.
  # It reads the header only; wraps and ciphertext stay opaque.
  #
  # `created_at` and `expires_at` are the header's signed values, in
  # milliseconds since the Unix epoch. An item goes at `expires_at`, on
  # withdraw, or with its last delivery (21.10); deliveries cascade with it.
  def change do
    create table(:mailbox_items, primary_key: false) do
      # The client-generated item_id (21.1).
      add :id, :binary_id, primary_key: true

      add :sender_account_id, references(:accounts, type: :binary_id, on_delete: :delete_all),
        null: false

      add :sender_device_id,
          references(:devices, column: :device_id, type: :binary, on_delete: :delete_all),
          null: false

      add :header, :binary, null: false
      add :signature, :binary, null: false
      add :header_hash, :binary, null: false
      add :created_at, :bigint, null: false
      add :expires_at, :bigint, null: false
      add :padded_size, :integer, null: false
      add :recipients, :integer, null: false
      add :storage_key, :string, size: 64, null: false
      add :inserted_at, :utc_datetime_usec, null: false
    end

    # The sent list (21.6), newest first, and the stored-bytes cap (21.10).
    create index(:mailbox_items, [:sender_account_id, :created_at, :id])
    create index(:mailbox_items, [:sender_device_id])
    create index(:mailbox_items, [:expires_at])

    # One row per recipient device that has not acknowledged the item.
    create table(:mailbox_deliveries, primary_key: false) do
      add :item_id, references(:mailbox_items, type: :binary_id, on_delete: :delete_all),
        primary_key: true

      add :device_id,
          references(:devices, column: :device_id, type: :binary, on_delete: :delete_all),
          primary_key: true

      add :wrap, :binary, null: false
      # Fetches so far; at most 3 per (item, device) (21.6).
      add :fetch_count, :integer, null: false, default: 0
    end

    create index(:mailbox_deliveries, [:device_id])
  end
end
