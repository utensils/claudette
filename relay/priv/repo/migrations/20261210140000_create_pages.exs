defmodule ClaudetteRelay.Repo.Migrations.CreatePages do
  use Ecto.Migration

  # Phase 3 pages (relay/PROTOCOL.md section 22). A row lives until its last
  # signed `expires_at`, so an id is never reused while a link to it may still
  # circulate and a taken-down page keeps answering 410 (22.6). `content` is
  # cleared at unpublish and takedown; the sweeper deletes the row (and its
  # reports) at `expires_at`.
  def change do
    create table(:pages, primary_key: false) do
      # 16 random bytes from the publishing client (22.1). A secret.
      add :page_id, :binary, primary_key: true

      add :account_id, references(:accounts, type: :binary_id, on_delete: :delete_all),
        null: false

      # 1 = public page, 2 = private link.
      add :mode, :smallint, null: false
      # "live", "unpublished" or "taken_down".
      add :state, :string, size: 16, null: false
      add :revision, :bigint, null: false
      # The last signed expiry.
      add :expires_at, :utc_datetime_usec, null: false
      # The device that last published or republished the page.
      add :device_id, :binary, null: false
      add :content, :binary
      # 0 once the content is deleted, so it no longer counts toward the
      # account's stored bytes.
      add :content_size, :bigint, null: false, default: 0
      # SHA-256 of the publish operation's `page_op` bytes: a retry of the
      # identical publish returns the same answer (22.5).
      add :publish_op_hash, :binary, null: false

      # Report counts (22.6), kept however many reports arrive.
      add :reports_total, :integer, null: false, default: 0
      add :reports_spam, :integer, null: false, default: 0
      add :reports_phishing, :integer, null: false, default: 0
      add :reports_malware, :integer, null: false, default: 0
      add :reports_illegal, :integer, null: false, default: 0
      add :reports_abuse, :integer, null: false, default: 0
      add :reports_other, :integer, null: false, default: 0
      # Reports were dropped between the first 50 and the newest 50.
      add :reports_capped, :boolean, null: false, default: false

      timestamps(type: :utc_datetime_usec)
    end

    create index(:pages, [:account_id, :expires_at])
    create index(:pages, [:expires_at])

    # The stored reports: the first 50 and the newest 50 of each page.
    create table(:page_reports) do
      add :page_id, references(:pages, column: :page_id, type: :binary, on_delete: :delete_all),
        null: false

      # 1 for the page's first report, counting every report received.
      add :seq, :integer, null: false
      add :reason, :string, size: 16, null: false
      add :details, :text, null: false
      timestamps(type: :utc_datetime_usec, updated_at: false)
    end

    create unique_index(:page_reports, [:page_id, :seq])
  end
end
