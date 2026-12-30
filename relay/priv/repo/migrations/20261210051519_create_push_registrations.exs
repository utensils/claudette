defmodule ClaudetteRelay.Repo.Migrations.CreatePushRegistrations do
  use Ecto.Migration

  # Phase 4 push wake (relay/PROTOCOL.md section 13): at most one platform
  # push token per device, written only by that device over its own control
  # socket. Rows are deleted when the device is revoked or its account is
  # recovered (`Devices.revoked/2`); the sweeper also drops rows of devices
  # that are no longer active, and wakes re-check the device anyway.
  def change do
    create table(:push_registrations, primary_key: false) do
      add :device_id,
          references(:devices, column: :device_id, type: :binary, on_delete: :delete_all),
          primary_key: true

      add :account_id, references(:accounts, type: :binary_id, on_delete: :delete_all),
        null: false

      # "apns" or "fcm".
      add :platform, :string, size: 8, null: false
      add :token, :text, null: false
      # SHA-256 of platform and token: one registration per platform token,
      # so a phone that re-enrols under a new key is not woken twice.
      add :token_hash, :binary, null: false
      # APNs only: "production" or "sandbox".
      add :environment, :string, size: 16
      timestamps(type: :utc_datetime_usec)
    end

    create unique_index(:push_registrations, [:token_hash])
    create index(:push_registrations, [:account_id])
  end
end
