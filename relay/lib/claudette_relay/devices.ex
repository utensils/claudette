defmodule ClaudetteRelay.Devices do
  @moduledoc """
  Device keys and the signed, hash-chained device log (PROTOCOL.md section 6).

  The relay stores public keys and signed records only; it never holds a
  private key and cannot write to a log. Every append is checked against the
  rules of 6.3 inside a transaction that locks the account row, so appends to
  one account are serialised and a stale `seq` gets `seq_conflict`. The
  `devices` table is derived from verified entries and is never written
  otherwise.
  """

  import Ecto.Query

  require Logger

  alias ClaudetteRelay.{Config, Pipe, Repo, Tokens}
  alias ClaudetteRelay.Protocol.{Encoding, Keys, Layouts}
  alias ClaudetteRelay.Realtime.Notify
  alias ClaudetteRelay.Schemas.{Account, Device, LogEntry, RecentConnect}

  @doc "The active device with this id, joined to its current account epoch, or nil."
  def active_device(<<_::binary-size(32)>> = device_id) do
    Repo.one(
      from d in Device,
        join: a in Account,
        on: a.id == d.account_id and a.log_epoch == d.epoch,
        where: d.device_id == ^device_id and is_nil(d.revoked_seq) and is_nil(d.revoked_at)
    )
  end

  def active_device(_), do: nil

  @doc """
  Whether `device_id` is an active device of `account_id` in its current
  epoch. Every entry point that holds only a token, an open socket or a pipe
  ticket asks this: `revoked/2` cuts those off, but it runs after the revoke
  has committed and may fail. One lookup by the primary keys of `devices` and
  `accounts`.
  """
  def active_in_account?(account_id, device_id),
    do: match?(%Device{account_id: ^account_id}, active_device(device_id))

  @doc "Whether this id ever appeared as a device, in any account or epoch."
  def known_device?(device_id),
    do: Repo.exists?(from d in Device, where: d.device_id == ^device_id)

  @doc "The head `%{seq, hash}` of the account's current log, or nil when empty."
  def head(account_id) do
    query =
      from e in LogEntry,
        join: a in Account,
        on: a.id == e.account_id and a.log_epoch == e.epoch,
        where: e.account_id == ^account_id,
        order_by: [desc: e.seq],
        limit: 1

    case Repo.one(query) do
      nil -> nil
      entry -> head_json(entry)
    end
  end

  @doc "Wire entries of the current log from `since_seq`, at most `limit`."
  def entries(account_id, since_seq \\ 0, limit \\ nil) do
    query =
      from e in LogEntry,
        join: a in Account,
        on: a.id == e.account_id and a.log_epoch == e.epoch,
        where: e.account_id == ^account_id and e.seq >= ^since_seq,
        order_by: e.seq

    query = if limit, do: limit(query, ^limit), else: query
    query |> Repo.all() |> Enum.map(&entry_json/1)
  end

  @doc "The JSON form of an entry (6.2)."
  def entry_json(%LogEntry{} = e),
    do: %{seq: e.seq, record: Encoding.b64(e.record), signature: Encoding.b64(e.signature)}

  defp head_json(%LogEntry{seq: seq, entry_hash: hash}), do: %{seq: seq, hash: Encoding.b64(hash)}

  @doc """
  Decodes a wire entry `%{"seq", "record", "signature"}`. Returns
  `{:ok, {record, signature, parsed}}`, `{:error, :invalid_request}` for a
  malformed encoding, or `{:error, :device_log_invalid}` for a record that does
  not parse or whose JSON seq differs.
  """
  def decode_entry(%{"seq" => seq, "record" => record_b64, "signature" => sig_b64})
      when is_integer(seq) do
    with {:ok, record} <- Encoding.decode_b64(record_b64),
         {:ok, sig} <- Encoding.decode_b64(sig_b64, 64) do
      case Layouts.parse_device_record(record) do
        {:ok, %{seq: ^seq} = parsed} -> {:ok, {record, sig, parsed}}
        _ -> {:error, :device_log_invalid}
      end
    else
      _ -> {:error, :invalid_request}
    end
  end

  def decode_entry(_), do: {:error, :invalid_request}

  @doc """
  Appends one entry to the account's current log after checking every rule of
  6.3. Options:

    * `:root` - the entry must be `seq = 0` (`log_not_empty` otherwise).
    * `:only` - `:add` or `:revoke`: the record type allowed.
    * `:check` - `fn parsed -> :ok | {:error, code} end`, run inside the
      transaction after the log rules (enrolment matching, 6.4).
    * `:before_insert` - `fn parsed -> :ok | {:error, code} end`, run inside
      the transaction, holding the account lock, just before the insert.
    * `:after_insert` - the same, just after the entry and its device row are
      written: what must commit together with them.

  Returns `{:ok, %{head: head, parsed: parsed}}` or `{:error, code}`. Call
  `after_append/2` once the transaction has committed.
  """
  def append(account_id, entry, opts \\ []) do
    with {:ok, {record, sig, parsed}} <- decode_entry(entry) do
      Repo.transaction(fn ->
        case do_append(account_id, record, sig, parsed, opts) do
          {:ok, result} -> result
          {:error, code} -> Repo.rollback(code)
        end
      end)
    end
  rescue
    # Defence in depth: the account lock serialises appends, and the unique
    # index catches anything that slips past it.
    e in Ecto.ConstraintError ->
      if e.type == :unique, do: {:error, :seq_conflict}, else: reraise(e, __STACKTRACE__)
  end

  defp do_append(account_id, record, sig, parsed, opts) do
    account =
      Repo.one(from a in Account, where: a.id == ^account_id, lock: "FOR UPDATE")

    with %Account{} <- account || {:error, :device_log_invalid},
         :ok <- check_type(parsed, opts[:only]),
         {:ok, account_bin} <- Encoding.uuid_to_bin(account_id),
         :ok <-
           if(parsed.account_id == account_bin, do: :ok, else: {:error, :device_log_invalid}),
         last = last_entry(account),
         :ok <- check_seq(parsed, last, opts[:root]),
         :ok <- check_token(opts[:token_id]),
         :ok <- check_prev(parsed, last),
         :ok <-
           if(Keys.verify(record, sig, parsed.signer),
             do: :ok,
             else: {:error, :device_log_invalid}
           ),
         :ok <- check_signer(parsed, account),
         :ok <- check_subject(parsed, account),
         :ok <- run_hook(opts[:check], parsed),
         :ok <- run_hook(opts[:before_insert], parsed) do
      entry_hash = Keys.sha256(record <> sig)
      now = DateTime.utc_now()

      Repo.insert!(%LogEntry{
        account_id: account_id,
        epoch: account.log_epoch,
        seq: parsed.seq,
        record: record,
        signature: sig,
        entry_hash: entry_hash,
        inserted_at: now
      })

      apply_to_devices(parsed, account, now)

      with :ok <- run_hook(opts[:after_insert], parsed),
           do: {:ok, %{head: %{seq: parsed.seq, hash: Encoding.b64(entry_hash)}, parsed: parsed}}
    end
  end

  # The poster's token, re-checked under the account lock: a recovery that
  # committed after the request was authenticated has revoked it (5.2).
  defp check_token(nil), do: :ok

  defp check_token(token_id),
    do: if(Tokens.live?(token_id), do: :ok, else: {:error, :token_revoked})

  defp check_type(_parsed, nil), do: :ok
  defp check_type(%{type: type}, type), do: :ok
  defp check_type(_, _), do: {:error, :device_log_invalid}

  defp last_entry(account) do
    Repo.one(
      from e in LogEntry,
        where: e.account_id == ^account.id and e.epoch == ^account.log_epoch,
        order_by: [desc: e.seq],
        limit: 1
    )
  end

  defp check_seq(_parsed, %LogEntry{}, true), do: {:error, :log_not_empty}
  defp check_seq(%{seq: 0}, nil, _root), do: :ok
  defp check_seq(_parsed, nil, true), do: {:error, :device_log_invalid}
  defp check_seq(%{seq: seq}, %LogEntry{seq: last}, _) when seq == last + 1, do: :ok
  defp check_seq(_parsed, _last, _root), do: {:error, :seq_conflict}

  defp check_prev(%{seq: 0, prev_hash: <<0::256>>}, nil), do: :ok
  defp check_prev(%{prev_hash: hash}, %LogEntry{entry_hash: hash}), do: :ok
  defp check_prev(_, _), do: {:error, :device_log_invalid}

  # Rule 5 and rule 6.
  defp check_signer(%{seq: 0, type: :add, signer: s, subject: s}, _account), do: :ok
  defp check_signer(%{seq: 0}, _account), do: {:error, :device_log_invalid}

  defp check_signer(%{signer: signer}, account) do
    if active_in?(signer, account), do: :ok, else: {:error, :device_log_invalid}
  end

  # Rule 7 (add) and rule 8 (revoke).
  defp check_subject(%{type: :add} = p, _account) do
    cond do
      known_device?(p.subject) ->
        {:error, :device_log_invalid}

      Keys.weak_ed25519?(p.subject) or Keys.weak_x25519?(p.x25519_pub) ->
        {:error, :device_log_invalid}

      not Keys.verify(Layouts.x25519_binding(p.subject, p.x25519_pub), p.binding_sig, p.subject) ->
        {:error, :device_log_invalid}

      true ->
        :ok
    end
  end

  defp check_subject(%{type: :revoke, subject: subject}, account) do
    cond do
      not active_in?(subject, account) -> {:error, :device_log_invalid}
      active_count(account) <= 1 -> {:error, :device_log_invalid}
      true -> :ok
    end
  end

  defp run_hook(nil, _parsed), do: :ok
  defp run_hook(fun, parsed), do: fun.(parsed)

  defp active_in?(device_id, account) do
    Repo.exists?(
      from d in Device,
        where:
          d.device_id == ^device_id and d.account_id == ^account.id and
            d.epoch == ^account.log_epoch and is_nil(d.revoked_seq) and is_nil(d.revoked_at)
    )
  end

  defp active_count(account) do
    Repo.aggregate(
      from(d in Device,
        where:
          d.account_id == ^account.id and d.epoch == ^account.log_epoch and
            is_nil(d.revoked_seq) and is_nil(d.revoked_at)
      ),
      :count
    )
  end

  defp apply_to_devices(%{type: :add} = p, account, now) do
    Repo.insert!(%Device{
      device_id: p.subject,
      account_id: account.id,
      epoch: account.log_epoch,
      x25519_pub: p.x25519_pub,
      binding_sig: p.binding_sig,
      device_kind: p.device_kind,
      name: p.name,
      added_seq: p.seq,
      inserted_at: now,
      updated_at: now
    })
  end

  defp apply_to_devices(%{type: :revoke} = p, _account, now) do
    Repo.update_all(from(d in Device, where: d.device_id == ^p.subject),
      set: [revoked_seq: p.seq, revoked_at: now, updated_at: now]
    )
  end

  @doc """
  Side effects of a committed append (6.5, 6.6): on a revoke, revoke the
  subject's tokens, tell it `device_revoked`, close its sockets and pipes; then
  announce the new head to the account and to recent peers of other accounts.
  """
  def after_append(account_id, %{head: head, parsed: parsed}) do
    if parsed.type == :revoke, do: revoked(account_id, [parsed.subject])
    # The append has committed: a failure here must not cost its reply.
    side_effect("announcing the new log head", fn -> announce(account_id, head) end)
    :ok
  end

  @doc """
  Revocation side effects for devices that are no longer active. Always `:ok`:
  the revoke has committed, so a step that fails is logged and the others
  still run, for every device.
  """
  def revoked(account_id, device_ids) do
    for device_id <- device_ids do
      # The device hears why before its sockets close.
      side_effect("the device_revoked push", fn ->
        Notify.device(device_id, "device_revoked", %{device_id: Encoding.b64(device_id)})
      end)

      side_effect("revoking the tokens", fn -> Tokens.revoke_device(account_id, device_id) end)
      side_effect("closing the pipes", fn -> Pipe.close_device(device_id, 4010) end)
    end

    # A revoked device is never woken again (13.1).
    side_effect("deleting the push registrations", fn ->
      ClaudetteRelay.Push.delete_for_devices(device_ids)
    end)

    # Its mailbox deliveries and the items it sent go, and any item left
    # with no delivery (21.10); the sweeper deletes what a failure leaves.
    # Recovery passes every device of the account.
    side_effect("the mailbox clean-up", fn ->
      ClaudetteRelay.Mailbox.delete_for_devices(device_ids)
    end)

    :ok
  end

  # Logs the kind of failure only: a database error can quote the row values.
  defp side_effect(step, fun) do
    fun.()
  rescue
    e -> side_effect_failed(step, inspect(e.__struct__))
  catch
    kind, _reason -> side_effect_failed(step, to_string(kind))
  end

  defp side_effect_failed(step, kind),
    do: Logger.error("after a device log append, #{step} failed (#{kind})")

  @doc "Sends `device_log_updated` on `user:<account>` and to recent peers (6.6)."
  def announce(account_id, head) do
    payload = %{account_id: account_id, head: head}
    Notify.user(account_id, "device_log_updated", payload)
    Enum.each(recent_peer_devices(account_id), &Notify.device(&1, "device_log_updated", payload))
  end

  # Devices of other accounts that, within the window, had a connect request
  # accepted with a device of this account, in either direction.
  defp recent_peer_devices(account_id) do
    since = DateTime.add(DateTime.utc_now(), -Config.timeout(:recent_connect_s), :second)

    guests =
      from r in RecentConnect,
        where:
          r.host_account_id == ^account_id and r.guest_account_id != ^account_id and
            r.accepted_at >= ^since,
        select: r.guest_device_id

    hosts =
      from r in RecentConnect,
        where:
          r.guest_account_id == ^account_id and r.host_account_id != ^account_id and
            r.accepted_at >= ^since,
        select: r.host_device_id

    (Repo.all(guests) ++ Repo.all(hosts)) |> Enum.uniq()
  end

  @doc """
  Whether `reader` (an active device of `reader_account`) may read the log of
  `account_id` (6.6): its own account, a team shared with that account, or a
  recent connect offer from that account to the reader, or an accepted request
  from the reader to it. With the mailbox on (phase 3), also: that account
  sent an item with a pending delivery to the reader, or the reader's account
  may address that account under 21.8, evaluated per account.
  """
  def can_read_log?(reader_account, _reader_device, reader_account), do: true

  def can_read_log?(reader_account, reader_device, account_id) do
    since = DateTime.add(DateTime.utc_now(), -Config.timeout(:recent_connect_s), :second)

    ClaudetteRelay.Teams.share_team?(reader_account, account_id) or
      Repo.exists?(
        from r in RecentConnect,
          where:
            (r.guest_account_id == ^account_id and r.host_device_id == ^reader_device and
               r.offered_at >= ^since) or
              (r.guest_device_id == ^reader_device and r.host_account_id == ^account_id and
                 r.accepted_at >= ^since)
      ) or mailbox_can_read_log?(reader_account, reader_device, account_id)
  end

  # 6.6, phase 3. A sender gets no access to a recipient's log from posting:
  # the pending-delivery rule lets only the recipient read the sender's.
  defp mailbox_can_read_log?(reader_account, reader_device, account_id) do
    ClaudetteRelay.Mailbox.enabled?() and
      (ClaudetteRelay.Mailbox.pending_from?(account_id, reader_device) or
         ClaudetteRelay.Mailbox.may_address_account?(reader_account, account_id))
  end

  @doc "Ids of the account's active devices."
  def active_device_ids(account_id) do
    Repo.all(
      from d in Device,
        join: a in Account,
        on: a.id == d.account_id and a.log_epoch == d.epoch,
        where: d.account_id == ^account_id and is_nil(d.revoked_seq) and is_nil(d.revoked_at),
        select: d.device_id
    )
  end

  @doc "Every device id of the account's current epoch, for recovery (5.2)."
  def account_device_ids(account_id) do
    Repo.all(from d in Device, where: d.account_id == ^account_id, select: d.device_id)
  end
end
