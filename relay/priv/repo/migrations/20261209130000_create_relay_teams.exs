defmodule ClaudetteRelay.Repo.Migrations.CreateRelayTeams do
  use Ecto.Migration

  # Phase 2 teams (relay/PROTOCOL.md section 12). Teams are visibility and
  # reachability only; the relay stores no roles (B12).
  #
  # Shared devices and invites hang off the membership row through a
  # composite foreign key with ON DELETE CASCADE, so removing a member (or
  # deleting the team) drops that member's shared devices and the invites it
  # created in the same statement: nothing a former member left behind can
  # keep a device visible or let anyone in.
  def change do
    create table(:teams, primary_key: false) do
      add :id, :binary_id, primary_key: true
      add :name, :string, size: 64, null: false
      add :created_by_account_id, :binary_id, null: false
      # Who may rename the team and remove members. Moves to the
      # longest-standing member when the owner leaves; the team is deleted
      # when its last member leaves.
      add :owner_account_id, :binary_id, null: false
      timestamps(type: :utc_datetime_usec)
    end

    create table(:team_members, primary_key: false) do
      add :team_id, references(:teams, type: :binary_id, on_delete: :delete_all),
        null: false,
        primary_key: true

      add :account_id, references(:accounts, type: :binary_id, on_delete: :delete_all),
        null: false,
        primary_key: true

      add :joined_at, :utc_datetime_usec, null: false
    end

    create index(:team_members, [:account_id])

    create table(:team_shared_devices, primary_key: false) do
      add :team_id,
          references(:team_members,
            column: :team_id,
            type: :binary_id,
            with: [account_id: :account_id],
            match: :full,
            on_delete: :delete_all
          ),
          null: false,
          primary_key: true

      add :device_id, :binary, null: false, primary_key: true
      add :account_id, :binary_id, null: false
      add :inserted_at, :utc_datetime_usec, null: false
    end

    create index(:team_shared_devices, [:device_id])

    create table(:team_invites, primary_key: false) do
      # Generated and signed by the inviter's device (12.3).
      add :id, :binary_id, primary_key: true

      add :team_id,
          references(:team_members,
            column: :team_id,
            type: :binary_id,
            with: [inviter_account_id: :account_id],
            match: :full,
            on_delete: :delete_all
          ),
          null: false

      add :inviter_account_id, :binary_id, null: false
      add :inviter_device_id, :binary, null: false
      # Exactly one of these is set: a targeted invite names an account, a
      # link invite stores SHA-256 of its secret.
      add :target_account_id, references(:accounts, type: :binary_id, on_delete: :delete_all)
      add :secret_hash, :binary
      add :record, :binary, null: false
      add :signature, :binary, null: false
      add :expires_at, :utc_datetime_usec, null: false
      add :used_at, :utc_datetime_usec
      add :used_by_account_id, :binary_id
      add :declined_at, :utc_datetime_usec
      add :inserted_at, :utc_datetime_usec, null: false
    end

    create index(:team_invites, [:team_id])
    create index(:team_invites, [:target_account_id])
    create index(:team_invites, [:expires_at])

    create constraint(:team_invites, :team_invites_target_xor_secret,
             check: "(target_account_id IS NULL) <> (secret_hash IS NULL)"
           )
  end
end
