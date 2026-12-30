defmodule ClaudetteRelay.Repo.Migrations.CreateRelayPhase1 do
  use Ecto.Migration

  # Phase 1 relay state (relay/PROTOCOL.md sections 5 and 6). Secrets are
  # stored only as SHA-256 hashes: tokens, poll secrets, invite and enrolment
  # codes, ticket secrets, nonces and OIDC state.
  def change do
    create table(:accounts, primary_key: false) do
      add :id, :binary_id, primary_key: true
      add :display_name, :string, size: 64, null: false
      add :oidc_iss, :text
      add :oidc_sub, :text
      # Bumped by a recovery code (5.2). Log entries and devices of an older
      # epoch are archived: no longer served, every device revoked.
      add :log_epoch, :integer, null: false, default: 0
      timestamps(type: :utc_datetime_usec)
    end

    create unique_index(:accounts, [:oidc_iss, :oidc_sub],
             where: "oidc_iss IS NOT NULL",
             name: :accounts_oidc_identity_index
           )

    create table(:invites, primary_key: false) do
      add :id, :binary_id, primary_key: true
      add :code_hash, :binary, null: false
      add :uses_left, :integer, null: false
      add :expires_at, :utc_datetime_usec, null: false
      add :recover_account_id, references(:accounts, type: :binary_id, on_delete: :delete_all)
      timestamps(type: :utc_datetime_usec, updated_at: false)
    end

    create unique_index(:invites, [:code_hash])

    create table(:tokens, primary_key: false) do
      add :id, :binary_id, primary_key: true
      add :token_hash, :binary, null: false
      add :kind, :string, null: false

      add :account_id, references(:accounts, type: :binary_id, on_delete: :delete_all),
        null: false

      # nil while the pair is pre-enrolment (5.1).
      add :device_id, :binary
      add :family_id, :binary_id, null: false
      add :expires_at, :utc_datetime_usec, null: false
      # Refresh tokens only: set when rotated. Presenting it again is reuse.
      add :used_at, :utc_datetime_usec
      add :revoked_at, :utc_datetime_usec
      timestamps(type: :utc_datetime_usec, updated_at: false)
    end

    create unique_index(:tokens, [:token_hash])
    create index(:tokens, [:family_id])
    create index(:tokens, [:account_id, :device_id])

    create table(:nonces, primary_key: false) do
      add :id, :binary_id, primary_key: true
      add :purpose, :string, null: false
      add :nonce_hash, :binary, null: false
      # No foreign key: /tokens/nonce answers for unknown accounts too (5.4).
      add :account_id, :binary_id, null: false
      add :device_id, :binary, null: false
      # Socket nonces are bound to the access token that requested them (7.2).
      add :token_id, :binary_id
      add :expires_at, :utc_datetime_usec, null: false
      timestamps(type: :utc_datetime_usec, updated_at: false)
    end

    create unique_index(:nonces, [:nonce_hash])
    create index(:nonces, [:purpose, :account_id, :device_id])

    create table(:device_log_entries, primary_key: false) do
      add :account_id, references(:accounts, type: :binary_id, on_delete: :delete_all),
        null: false

      add :epoch, :integer, null: false
      add :seq, :bigint, null: false
      add :record, :binary, null: false
      add :signature, :binary, null: false
      add :entry_hash, :binary, null: false
      timestamps(type: :utc_datetime_usec, updated_at: false)
    end

    # Two racing appends of the same seq: one insert fails (seq_conflict, 6.3).
    create unique_index(:device_log_entries, [:account_id, :epoch, :seq])

    # Derived from verified log entries only; the log is the source of truth.
    create table(:devices, primary_key: false) do
      add :device_id, :binary, primary_key: true

      add :account_id, references(:accounts, type: :binary_id, on_delete: :delete_all),
        null: false

      add :epoch, :integer, null: false
      add :x25519_pub, :binary, null: false
      add :binding_sig, :binary, null: false
      add :device_kind, :integer, null: false
      add :name, :string, null: false
      add :added_seq, :bigint, null: false
      add :revoked_seq, :bigint
      add :revoked_at, :utc_datetime_usec
      timestamps(type: :utc_datetime_usec)
    end

    create index(:devices, [:account_id, :epoch])

    create table(:enrol_tickets, primary_key: false) do
      add :id, :binary_id, primary_key: true

      add :account_id, references(:accounts, type: :binary_id, on_delete: :delete_all),
        null: false

      add :creator_device_id, :binary, null: false
      add :kind, :string, null: false
      add :code_hash, :binary, null: false
      add :secret_hash, :binary, null: false
      add :expires_at, :utc_datetime_usec, null: false
      add :consumed_at, :utc_datetime_usec
      add :revoked_at, :utc_datetime_usec
      timestamps(type: :utc_datetime_usec, updated_at: false)
    end

    create unique_index(:enrol_tickets, [:code_hash])
    create unique_index(:enrol_tickets, [:secret_hash])
    create index(:enrol_tickets, [:account_id])

    create table(:enrolments, primary_key: false) do
      add :id, :binary_id, primary_key: true

      add :account_id, references(:accounts, type: :binary_id, on_delete: :delete_all),
        null: false

      add :via, :string, null: false
      add :ticket_id, :binary_id
      # Ticket enrolments: only the ticket's creator is told and may approve.
      add :approver_device_id, :binary
      add :pre_token_family_id, :binary_id
      add :device_id, :binary, null: false
      add :x25519_pub, :binary, null: false
      add :binding_sig, :binary, null: false
      add :device_kind, :integer, null: false
      add :name, :string, null: false
      add :request, :binary, null: false
      add :signature, :binary, null: false
      add :poll_secret_hash, :binary, null: false
      add :status, :string, null: false
      add :expires_at, :utc_datetime_usec, null: false
      timestamps(type: :utc_datetime_usec)
    end

    create index(:enrolments, [:account_id, :status])

    create table(:login_requests, primary_key: false) do
      add :id, :binary_id, primary_key: true
      add :poll_secret_hash, :binary, null: false
      add :device_name, :string, null: false
      add :user_code, :string, null: false
      # pending -> opened -> awaiting_approval -> complete | denied
      add :status, :string, null: false
      add :state_hash, :binary
      add :csrf_hash, :binary
      # Needed in the clear for the token exchange; deleted with the login.
      add :oidc_nonce, :string
      add :code_verifier, :string
      # The verified IdP identity, held between the callback and approval.
      add :oidc_iss, :text
      add :oidc_sub, :text
      add :oidc_name, :string
      add :account_id, references(:accounts, type: :binary_id, on_delete: :delete_all)
      add :account_created, :boolean, null: false, default: false
      add :last_polled_at, :utc_datetime_usec
      add :expires_at, :utc_datetime_usec, null: false
      timestamps(type: :utc_datetime_usec)
    end

    # Who may read whose log and who hears about whose log changes (6.6).
    create table(:recent_connects, primary_key: false) do
      add :id, :binary_id, primary_key: true
      add :request_id, :binary_id, null: false
      add :guest_account_id, :binary_id, null: false
      add :guest_device_id, :binary, null: false
      add :host_account_id, :binary_id, null: false
      add :host_device_id, :binary, null: false
      add :offered_at, :utc_datetime_usec, null: false
      add :accepted_at, :utc_datetime_usec
    end

    create unique_index(:recent_connects, [:request_id])
    create index(:recent_connects, [:guest_account_id, :offered_at])
    create index(:recent_connects, [:host_account_id, :offered_at])
  end
end
