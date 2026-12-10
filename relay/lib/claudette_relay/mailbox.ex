defmodule ClaudetteRelay.Mailbox do
  @moduledoc """
  The mailbox (PROTOCOL.md 21): end-to-end encrypted document versions held
  for a set of desktop devices until each has acknowledged its copy, the
  sender withdraws the item, or it expires.

  The relay reads the signed header and checks it, the signature and the
  addressing rule (21.8), to keep junk and unsolicited ciphertext out. It
  never opens a key wrap or the body; recipients verify everything again
  (21.9). Bodies live in `ClaudetteRelay.Mailbox.Storage`; headers, wraps and
  deliveries in the database.

  Every read filters on `expires_at`, so the sweeper deleting an expired item
  never changes an answer (21.10: an expired item is `not_found` everywhere,
  and its id is free again).

  Locks. A post writes its body first, then in one transaction takes the
  sender account row `FOR SHARE` (`Tokens.lock_account_shared/1`), like token
  issuance, and the recipients' account rows `FOR SHARE` in ascending order,
  so it serialises with a revoke append or a recovery of any of them; then
  transaction-scoped advisory locks on the sender account and on each
  recipient device, in ascending order, so the caps are exact and two posts
  never cross. It re-checks the addressing rule under those locks: a revoke
  either committed first and the post is refused, or commits after and its
  clean-up deletes the new delivery.

  Item rows are always locked before delivery rows. Ack and withdraw lock the
  item and then delete deliveries; revocation and the sweeper run each delete
  as its own statement, so none holds a delivery while waiting for an item.
  """

  import Ecto.Query

  alias ClaudetteRelay.{Capabilities, Config, Repo, Teams, Tokens}
  alias ClaudetteRelay.Mailbox.Storage
  alias ClaudetteRelay.Protocol.{Encoding, Keys, MailboxLayouts}
  alias ClaudetteRelay.Realtime.Notify
  alias ClaudetteRelay.Schemas.{Account, Device, MailboxDelivery, MailboxItem, RecentConnect}

  require Logger

  # Advisory lock classes (pg_advisory_xact_lock's first key) for post/3.
  @lock_account 1_280_001
  @lock_device 1_280_002

  @desktop 1

  # Bodies with no item row are deleted once they are this old.
  @orphan_body_age_s 3_600

  # created_at is a bigint; a larger cursor is malformed, not a query error.
  @max_int8 9_223_372_036_854_775_807

  @doc "Whether the mailbox is switched on (3.2)."
  def enabled?, do: Capabilities.enabled?(:mailbox)

  @doc "The largest request body a post may have (21.5): the item cap plus 64 KiB."
  def max_upload_bytes, do: Config.limit(:mailbox_item_max_bytes) + 65_536

  defp now_ms, do: System.system_time(:millisecond)

  ## Post (21.6)

  @doc """
  Stores an item from `item_upload` bytes. `ctx` has `:account_id`,
  `:account_bin` and `:device_id` from the caller's device-bound token;
  `received_ms` is the relay's clock when the request's headers arrived.

  Runs the checks of 21.6 in its order. Returns `{:ok, %{item_id,
  expires_at, recipients}}` (also for an identical re-post), or `{:error,
  code}`, `{:error, {code, device_ids}}` for `not_reachable` and
  `mailbox_full`.
  """
  def post(ctx, body, received_ms) do
    max_recipients = Config.limit(:mailbox_max_recipients)
    max_expiry_ms = Config.limit(:mailbox_max_expiry_seconds) * 1000
    skew_ms = Config.timeout(:clock_skew_s) * 1000

    with {:ok, up} <- ok_or(MailboxLayouts.parse_upload(body, max_recipients), :invalid_request),
         p = up.parsed,
         :ok <- check(p.origin == Config.origin(), :invalid_request),
         :ok <-
           check(
             p.sender_account_id == ctx.account_bin and p.sender_device_id == ctx.device_id,
             :invalid_request
           ),
         :ok <- check(active_in?(ctx.device_id, ctx.account_id), :device_revoked),
         :new <- stored(up),
         :ok <- check(abs(p.created_at - received_ms) <= skew_ms, :clock_skew),
         :ok <-
           check(
             p.expires_at > p.created_at and p.expires_at - p.created_at <= max_expiry_ms,
             :invalid_request
           ),
         :ok <- check(MailboxLayouts.bucket?(p.padded_size), :invalid_request),
         :ok <- check(p.padded_size <= Config.limit(:mailbox_item_max_bytes), :item_too_large),
         :ok <- check(Keys.sha256(up.ciphertext) == p.body_hash, :invalid_request),
         :ok <-
           check(Keys.verify(up.header, up.signature, p.sender_device_id), :signature_invalid),
         :ok <- addressable(ctx.account_id, p.recipients) do
      store(ctx, up)
    end
  end

  # 21.6: the stored-header check runs before the time and addressing checks,
  # so a client can retry a post whose answer it lost. An identical header of
  # an item still stored gets the same answer; any other reuse of a stored
  # id is invalid_request; an expired, unswept item no longer counts.
  defp stored(up) do
    item_id = Encoding.bin_to_uuid(up.parsed.item_id)
    now = now_ms()

    case Repo.one(from i in MailboxItem, where: i.id == ^item_id and i.expires_at > ^now) do
      nil -> :new
      item -> repeat(item, Keys.sha256(up.header))
    end
  end

  defp repeat(%MailboxItem{header_hash: hash} = item, hash),
    do: {:ok, %{item_id: item.id, expires_at: item.expires_at, recipients: item.recipients}}

  defp repeat(_item, _hash), do: {:error, :invalid_request}

  # 21.8, per recipient: active in its account's current epoch, a desktop,
  # and in an account the sender may address. Every failing device is listed.
  defp addressable(sender_account, recipients) do
    found =
      Repo.all(
        from d in Device,
          join: a in Account,
          on: a.id == d.account_id and a.log_epoch == d.epoch,
          where:
            d.device_id in ^recipients and is_nil(d.revoked_seq) and is_nil(d.revoked_at) and
              d.device_kind == @desktop,
          select: {d.device_id, d.account_id}
      )
      |> Map.new()

    allowed =
      found
      |> Map.values()
      |> Enum.uniq()
      |> Enum.filter(&may_address_account?(sender_account, &1))
      |> MapSet.new()

    case Enum.reject(recipients, &MapSet.member?(allowed, Map.get(found, &1))) do
      [] -> :ok
      failing -> {:error, {:not_reachable, failing}}
    end
  end

  @doc """
  The account part of the relay's addressing rule (21.8), evaluated per
  account: the same account, an account sharing a team (only while `teams`
  is on), or one with which either account had a connect request accepted,
  between any of their devices, within `recent_connect_s`.
  """
  def may_address_account?(account, account), do: true

  def may_address_account?(sender_account, recipient_account) do
    since = DateTime.add(DateTime.utc_now(), -Config.timeout(:recent_connect_s), :second)

    Teams.share_team?(sender_account, recipient_account) or
      Repo.exists?(
        from r in RecentConnect,
          where:
            ((r.guest_account_id == ^sender_account and r.host_account_id == ^recipient_account) or
               (r.guest_account_id == ^recipient_account and
                  r.host_account_id == ^sender_account)) and r.accepted_at >= ^since
      )
  end

  # The body is written before the transaction, so no lock is held during the
  # write; every refusal deletes it, and the sweeper deletes a body whose row
  # never appeared (`prune_bodies/1`).
  defp store(ctx, up) do
    storage_key = Encoding.new_id()

    case Storage.put(storage_key, up.ciphertext) do
      :ok -> store(ctx, up, storage_key)
      {:error, reason} -> raise "mailbox storage write failed: #{inspect(reason)}"
    end
  end

  defp store(ctx, up, storage_key) do
    p = up.parsed
    item_id = Encoding.bin_to_uuid(p.item_id)
    header_hash = Keys.sha256(up.header)

    result =
      Repo.transaction(fn ->
        Tokens.lock_account_shared(ctx.account_id)
        unless active_in?(ctx.device_id, ctx.account_id), do: Repo.rollback(:device_revoked)
        lock_recipient_accounts(ctx.account_id, p.recipients)

        advisory_lock(@lock_account, lock_key(ctx.account_id))

        # Ascending lock keys (not device ids: two ids may share a key), so
        # two posts never wait on each other in a cycle.
        p.recipients
        |> Enum.map(&lock_key/1)
        |> Enum.uniq()
        |> Enum.sort()
        |> Enum.each(&advisory_lock(@lock_device, &1))

        # Under the locks: a recipient revoked since the first check fails
        # the post here rather than keeping a delivery.
        with {:error, code} <- addressable(ctx.account_id, p.recipients),
             do: Repo.rollback(code)

        now = now_ms()

        case Repo.one(from i in MailboxItem, where: i.id == ^item_id, lock: "FOR UPDATE") do
          %MailboxItem{expires_at: exp, header_hash: ^header_hash} = item when exp > now ->
            {:repeat, item, []}

          %MailboxItem{expires_at: exp} when exp > now ->
            Repo.rollback(:invalid_request)

          expired ->
            # An expired item the sweeper has not reached yet no longer
            # exists for any request: its id is free (21.10).
            stale =
              if expired,
                do: delete_items(from(i in MailboxItem, where: i.id == ^item_id)),
                else: []

            with :ok <- within_quota(ctx.account_id, p.padded_size, now),
                 :ok <- within_pending(ctx.account_id, p.recipients, now) do
              insert(ctx, up, item_id, header_hash, storage_key)
              {:stored, nil, stale}
            else
              {:error, code} -> Repo.rollback(code)
            end
        end
      end)

    case result do
      {:ok, {:repeat, item, _}} ->
        # A racing identical post stored the item first; this body is spare.
        _ = Storage.delete(storage_key)
        {:ok, %{item_id: item.id, expires_at: item.expires_at, recipients: item.recipients}}

      {:ok, {:stored, nil, stale}} ->
        delete_blobs(stale)
        announce(item_id, p)
        {:ok, %{item_id: item_id, expires_at: p.expires_at, recipients: length(p.recipients)}}

      {:error, code} ->
        _ = Storage.delete(storage_key)
        {:error, code}
    end
  rescue
    # Two first posts of one item_id from different accounts: the second
    # insert meets the first's primary key.
    e in Ecto.ConstraintError ->
      _ = Storage.delete(storage_key)
      if e.type == :unique, do: {:error, :invalid_request}, else: reraise(e, __STACKTRACE__)
  end

  # The recipients' account rows, FOR SHARE, ascending (the sender's is held
  # already). A device's account never changes, so reading it first is safe.
  defp lock_recipient_accounts(sender_account, recipients) do
    ids =
      Repo.all(
        from d in Device,
          where: d.device_id in ^recipients and d.account_id != ^sender_account,
          distinct: true,
          select: d.account_id
      )

    Repo.all(
      from a in Account, where: a.id in ^ids, order_by: a.id, select: a.id, lock: "FOR SHARE"
    )
  end

  # 21.10: stored bytes of the sender account's unexpired items, each once.
  defp within_quota(account_id, padded_size, now) do
    stored =
      Repo.one(
        from i in MailboxItem,
          where: i.sender_account_id == ^account_id and i.expires_at > ^now,
          select: coalesce(sum(i.padded_size), 0)
      )

    if stored + padded_size > Config.limit(:mailbox_account_stored_bytes),
      do: {:error, :quota_exceeded},
      else: :ok
  end

  # 21.10: pending deliveries per recipient device, and per (sender account,
  # device). Every full device is listed, in the header's order.
  defp within_pending(account_id, recipients, now) do
    per_device = Config.limit(:mailbox_pending_per_device)
    per_pair = Config.policy(:mailbox_pending_per_sender_device)

    full =
      Repo.all(
        from d in MailboxDelivery,
          join: i in MailboxItem,
          on: i.id == d.item_id,
          where: d.device_id in ^recipients and i.expires_at > ^now,
          group_by: d.device_id,
          select:
            {d.device_id, count(d.item_id),
             filter(count(d.item_id), i.sender_account_id == ^account_id)}
      )
      |> Enum.filter(fn {_, total, from_sender} ->
        total >= per_device or from_sender >= per_pair
      end)
      |> MapSet.new(&elem(&1, 0))

    case Enum.filter(recipients, &MapSet.member?(full, &1)) do
      [] -> :ok
      devices -> {:error, {:mailbox_full, devices}}
    end
  end

  defp insert(ctx, up, item_id, header_hash, storage_key) do
    p = up.parsed

    Repo.insert!(%MailboxItem{
      id: item_id,
      sender_account_id: ctx.account_id,
      sender_device_id: ctx.device_id,
      header: up.header,
      signature: up.signature,
      header_hash: header_hash,
      created_at: p.created_at,
      expires_at: p.expires_at,
      padded_size: p.padded_size,
      recipients: length(p.recipients),
      storage_key: storage_key,
      inserted_at: DateTime.utc_now()
    })

    rows =
      Enum.zip_with(p.recipients, up.wraps, fn device_id, wrap ->
        %{item_id: item_id, device_id: device_id, wrap: wrap, fetch_count: 0}
      end)

    Repo.insert_all(MailboxDelivery, rows)
  end

  # 21.7: a hint to every recipient; not re-delivered.
  defp announce(item_id, p) do
    payload = %{
      item_id: item_id,
      sender_account_id: Encoding.bin_to_uuid(p.sender_account_id),
      sender_device_id: Encoding.b64(p.sender_device_id),
      padded_size: p.padded_size,
      expires_at: p.expires_at
    }

    Enum.each(p.recipients, &Notify.device(&1, "mailbox_item", payload))
  end

  ## Recipient side (21.6)

  @doc "Unexpired, unacknowledged deliveries to `device_id`, oldest first."
  def pending(device_id) do
    now = now_ms()

    Repo.all(
      from d in MailboxDelivery,
        join: i in MailboxItem,
        on: i.id == d.item_id,
        where: d.device_id == ^device_id and i.expires_at > ^now,
        order_by: [asc: i.created_at, asc: i.id],
        limit: ^Config.limit(:mailbox_pending_per_device),
        select: %{
          item_id: i.id,
          sender_account_id: i.sender_account_id,
          sender_device_id: i.sender_device_id,
          created_at: i.created_at,
          expires_at: i.expires_at,
          padded_size: i.padded_size
        }
    )
    |> Enum.map(&Map.update!(&1, :sender_device_id, fn id -> Encoding.b64(id) end))
  end

  @doc """
  One item's `item_delivery` for `device_id`, as iodata. Counts the fetch:
  after `mailbox_fetches_per_item` fetches the device gets `fetch_limit`
  until the item is gone (21.6). Returns `{:ok, iodata}` or `{:error, code}`.
  """
  def fetch(device_id, item_id) do
    with {:ok, _} <- ok_or(Encoding.uuid_to_bin(item_id), :not_found) do
      now = now_ms()
      max = Config.policy(:mailbox_fetches_per_item)

      counted =
        from d in MailboxDelivery,
          join: i in MailboxItem,
          on: i.id == d.item_id,
          where:
            d.item_id == ^item_id and d.device_id == ^device_id and i.expires_at > ^now and
              d.fetch_count < ^max,
          update: [inc: [fetch_count: 1]],
          select: {d.wrap, i.header, i.signature, i.storage_key}

      case Repo.update_all(counted, []) do
        {1, [{wrap, header, signature, key}]} ->
          case Storage.get(key) do
            {:ok, ciphertext} ->
              {:ok, MailboxLayouts.delivery(header, signature, wrap, ciphertext)}

            {:error, :not_found} ->
              # The body is gone and cannot come back: drop the item rather
              # than let recipients spend their fetches on it.
              Logger.warning("mailbox: a stored item's body is missing; the item is deleted")
              Repo.delete_all(from i in MailboxItem, where: i.id == ^item_id)
              {:error, :not_found}

            {:error, reason} ->
              # A storage fault: give the fetch back, and answer 500.
              Repo.update_all(
                from(d in MailboxDelivery,
                  where: d.item_id == ^item_id and d.device_id == ^device_id
                ),
                inc: [fetch_count: -1]
              )

              raise "mailbox storage read failed: #{inspect(reason)}"
          end

        {0, _} ->
          fetch_refusal(device_id, item_id, now)
      end
    end
  end

  # The delivery exists but its fetches are used up: fetch_limit until the
  # item expires (or is acknowledged or withdrawn); otherwise not_found.
  defp fetch_refusal(device_id, item_id, now) do
    expires_at =
      Repo.one(
        from d in MailboxDelivery,
          join: i in MailboxItem,
          on: i.id == d.item_id,
          where: d.item_id == ^item_id and d.device_id == ^device_id and i.expires_at > ^now,
          select: i.expires_at
      )

    case expires_at do
      nil -> {:error, :not_found}
      exp -> {:error, {:fetch_limit, max(div(exp - now + 999, 1000), 1)}}
    end
  end

  @doc "Deletes `device_id`'s delivery of an item, and the item with its last delivery."
  def ack(device_id, item_id) do
    with {:ok, _} <- ok_or(Encoding.uuid_to_bin(item_id), :not_found) do
      now = now_ms()

      result =
        Repo.transaction(fn ->
          item = lock_item(from(i in MailboxItem, where: i.id == ^item_id), now)

          {deleted, _} =
            Repo.delete_all(
              from d in MailboxDelivery,
                where: d.item_id == ^item_id and d.device_id == ^device_id
            )

          if deleted != 1, do: Repo.rollback(:not_found)

          if Repo.exists?(from d in MailboxDelivery, where: d.item_id == ^item_id) do
            []
          else
            Repo.delete_all(from i in MailboxItem, where: i.id == ^item_id)
            [item.storage_key]
          end
        end)

      with {:ok, keys} <- result do
        delete_blobs(keys)
        :ok
      end
    end
  end

  ## Sender side (21.6)

  @doc """
  Withdraws an unexpired item the account sent: deletes it and every
  remaining delivery. Returns `{:ok, pending}` or `{:error, :not_found}`.
  """
  def withdraw(account_id, item_id) do
    with {:ok, _} <- ok_or(Encoding.uuid_to_bin(item_id), :not_found) do
      now = now_ms()

      result =
        Repo.transaction(fn ->
          item =
            lock_item(
              from(i in MailboxItem,
                where: i.id == ^item_id and i.sender_account_id == ^account_id
              ),
              now
            )

          {pending, _} = Repo.delete_all(from d in MailboxDelivery, where: d.item_id == ^item_id)
          Repo.delete_all(from i in MailboxItem, where: i.id == ^item_id)
          {pending, item.storage_key}
        end)

      with {:ok, {pending, key}} <- result do
        delete_blobs([key])
        {:ok, pending}
      end
    end
  end

  @doc """
  The account's stored items, newest first by (`created_at`, `item_id`), at
  most `mailbox_sent_page_items`, strictly after the `before` cursor
  (`"<created_at>.<item_id>"`) when given. Returns `{:ok, %{items, more,
  next}}` or `{:error, :invalid_request}` for a malformed cursor.
  """
  def sent(account_id, before) do
    with {:ok, cursor} <- parse_cursor(before) do
      now = now_ms()
      page = Config.policy(:mailbox_sent_page_items)

      query =
        from i in MailboxItem,
          where: i.sender_account_id == ^account_id and i.expires_at > ^now,
          order_by: [desc: i.created_at, desc: i.id],
          limit: ^(page + 1)

      query =
        case cursor do
          nil ->
            query

          {created_at, id} ->
            where(
              query,
              [i],
              fragment("(?, ?) < (?, ?)", i.created_at, i.id, ^created_at, type(^id, :binary_id))
            )
        end

      {items, rest} = query |> Repo.all() |> Enum.split(page)
      pending = pending_devices(Enum.map(items, & &1.id))

      next =
        case {rest, List.last(items)} do
          {[_ | _], %MailboxItem{} = last} -> "#{last.created_at}.#{last.id}"
          _ -> nil
        end

      {:ok,
       %{
         items:
           Enum.map(items, fn i ->
             %{
               item_id: i.id,
               sender_device_id: Encoding.b64(i.sender_device_id),
               created_at: i.created_at,
               expires_at: i.expires_at,
               padded_size: i.padded_size,
               pending_device_ids: Map.get(pending, i.id, [])
             }
           end),
         more: rest != [],
         next: next
       }}
    end
  end

  defp parse_cursor(nil), do: {:ok, nil}

  defp parse_cursor(before) when is_binary(before) do
    with [ms, id] <- String.split(before, ".", parts: 2),
         {created_at, ""} when created_at >= 0 and created_at <= @max_int8 <- Integer.parse(ms),
         true <- Integer.to_string(created_at) == ms,
         {:ok, _} <- Encoding.uuid_to_bin(id) do
      {:ok, {created_at, id}}
    else
      _ -> {:error, :invalid_request}
    end
  end

  defp parse_cursor(_), do: {:error, :invalid_request}

  defp pending_devices([]), do: %{}

  defp pending_devices(item_ids) do
    Repo.all(
      from d in MailboxDelivery,
        where: d.item_id in ^item_ids,
        order_by: [asc: d.item_id, asc: d.device_id],
        select: {d.item_id, d.device_id}
    )
    |> Enum.group_by(&elem(&1, 0), &Encoding.b64(elem(&1, 1)))
  end

  ## Log reads (6.6, phase 3)

  @doc """
  Whether `sender_account` sent an unexpired item with a pending delivery to
  `device_id` (6.6): the recipient may then read the sender's log.
  """
  def pending_from?(sender_account, device_id) do
    now = now_ms()

    Repo.exists?(
      from d in MailboxDelivery,
        join: i in MailboxItem,
        on: i.id == d.item_id,
        where:
          d.device_id == ^device_id and i.sender_account_id == ^sender_account and
            i.expires_at > ^now
    )
  end

  ## Clean-up (21.10)

  @doc """
  Revocation and recovery (21.10): drops every delivery to these devices and
  every item they sent, then every item left with no delivery.
  """
  def delete_for_devices([]), do: :ok

  # Each delete is its own statement, never one transaction: a statement
  # that deleted deliveries never then waits for an item row an ack holds
  # (ack locks the item, then the delivery). An item left with no delivery
  # between two statements is gone for every read anyway, and the sweeper
  # catches any the last statement misses.
  def delete_for_devices(device_ids) when is_list(device_ids) do
    {_, item_ids} =
      Repo.delete_all(
        from d in MailboxDelivery, where: d.device_id in ^device_ids, select: d.item_id
      )

    sent = delete_items(from(i in MailboxItem, where: i.sender_device_id in ^device_ids))

    orphans =
      delete_items(orphaned(from(i in MailboxItem, where: i.id in ^Enum.uniq(item_ids))))

    delete_blobs(sent ++ orphans)
    :ok
  end

  @doc """
  The sweeper's pass (21.10): deletes expired items, deliveries to devices
  that are no longer active, items whose sender is no longer active, and
  items left with no delivery, each in its own statement (see
  `delete_for_devices/1`); then bodies older than an hour with no item, and
  partial writes (`prune_bodies/1`). Returns how many items it deleted.
  """
  def sweep(now \\ DateTime.utc_now()) do
    now = DateTime.to_unix(now, :millisecond)

    active =
      from d in Device,
        join: a in Account,
        on: a.id == d.account_id and a.log_epoch == d.epoch,
        where: is_nil(d.revoked_seq) and is_nil(d.revoked_at),
        select: d.device_id

    expired = delete_items(from(i in MailboxItem, where: i.expires_at <= ^now))
    Repo.delete_all(from d in MailboxDelivery, where: d.device_id not in subquery(active))

    inactive_senders =
      delete_items(from(i in MailboxItem, where: i.sender_device_id not in subquery(active)))

    keys = expired ++ inactive_senders ++ delete_items(orphaned(MailboxItem))
    delete_blobs(keys)
    prune_bodies(@orphan_body_age_s)
    length(keys)
  end

  @doc """
  Deletes bodies older than `max_age_s` that no item row names, and partial
  writes as old. A post writes its body before its transaction, so a crash
  between the two leaves one; the age keeps bodies of posts still in flight.
  Returns how many it deleted.
  """
  def prune_bodies(max_age_s) do
    partial = Storage.prune_partial(max_age_s)

    orphans =
      max_age_s
      |> Storage.stale()
      |> Enum.chunk_every(1_000)
      |> Enum.flat_map(fn keys ->
        known =
          MapSet.new(
            Repo.all(from i in MailboxItem, where: i.storage_key in ^keys, select: i.storage_key)
          )

        Enum.reject(keys, &MapSet.member?(known, &1))
      end)

    delete_blobs(orphans)
    partial + length(orphans)
  end

  @doc """
  With the mailbox on, checks at boot that the storage backend can write,
  read and delete, and raises otherwise, so a misconfigured directory fails
  fast rather than at the first post.
  """
  def check_storage! do
    if enabled?() do
      case Storage.check() do
        :ok -> :ok
        {:error, reason} -> raise "mailbox storage is not usable: #{inspect(reason)}"
      end
    end

    :ok
  end

  defp orphaned(query) do
    from i in query, where: i.id not in subquery(from(d in MailboxDelivery, select: d.item_id))
  end

  # Deletes the items (deliveries cascade) and returns their storage keys.
  defp delete_items(query) do
    {_, keys} = Repo.delete_all(select(query, [i], i.storage_key))
    keys
  end

  # After the rows are gone: a body whose row is deleted is never read again.
  defp delete_blobs(keys) do
    Enum.each(keys, fn key ->
      case Storage.delete(key) do
        :ok ->
          :ok

        {:error, reason} ->
          Logger.warning("mailbox: a body could not be deleted: #{inspect(reason)}")
      end
    end)
  end

  ## Helpers

  defp lock_item(query, now) do
    case Repo.one(from(i in query, where: i.expires_at > ^now, lock: "FOR UPDATE")) do
      nil -> Repo.rollback(:not_found)
      item -> item
    end
  end

  @doc "Whether `device_id` is active in `account_id`'s current log epoch."
  def active_in?(device_id, account_id) do
    Repo.exists?(
      from d in Device,
        join: a in Account,
        on: a.id == d.account_id and a.log_epoch == d.epoch,
        where:
          d.device_id == ^device_id and d.account_id == ^account_id and is_nil(d.revoked_seq) and
            is_nil(d.revoked_at)
    )
  end

  defp lock_key(term), do: :erlang.phash2(term, 2_147_483_647)

  defp advisory_lock(class, key),
    do: Repo.query!("SELECT pg_advisory_xact_lock($1::int, $2::int)", [class, key])

  defp check(true, _code), do: :ok
  defp check(_, code), do: {:error, code}

  defp ok_or({:ok, _} = ok, _code), do: ok
  defp ok_or(_, code), do: {:error, code}
end
