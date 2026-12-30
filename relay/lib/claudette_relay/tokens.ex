defmodule ClaudetteRelay.Tokens do
  @moduledoc """
  Opaque access and refresh tokens (PROTOCOL.md 5.1).

  Only `SHA-256(token)` is stored. Each sign-in starts a refresh family; a
  rotation consumes the old refresh token in one conditional `UPDATE`, so
  exactly one of two racing refreshes wins. Presenting a consumed refresh
  token revokes the whole family and closes its control sockets.
  """

  import Ecto.Query

  alias ClaudetteRelay.{Config, Devices, Repo}
  alias ClaudetteRelay.Protocol.{Encoding, Keys}
  alias ClaudetteRelay.Realtime.Notify
  alias ClaudetteRelay.Schemas.{Account, Token}

  @doc """
  Issues an access and refresh pair in `family_id` (a new family when nil) and
  returns the `tokens` JSON object.
  """
  def issue_pair(account_id, device_id, family_id \\ nil) do
    family_id = family_id || Encoding.new_id()
    now = DateTime.utc_now()
    access_ttl = Config.timeout(:access_ttl_s)
    refresh_ttl = Config.timeout(:refresh_ttl_s)
    access = "cra_" <> Encoding.b64(Keys.random(32))
    refresh = "crr_" <> Encoding.b64(Keys.random(32))

    rows =
      for {kind, value, ttl} <- [
            {"access", access, access_ttl},
            {"refresh", refresh, refresh_ttl}
          ] do
        %{
          id: Encoding.new_id(),
          token_hash: Keys.sha256(value),
          kind: kind,
          account_id: account_id,
          device_id: device_id,
          family_id: family_id,
          expires_at: DateTime.add(now, ttl, :second),
          inserted_at: now
        }
      end

    {2, _} = Repo.insert_all(Token, rows)

    %{
      account_id: account_id,
      device_id: device_id && Encoding.b64(device_id),
      access_token: access,
      access_expires_in: access_ttl,
      refresh_token: refresh,
      refresh_expires_in: refresh_ttl
    }
  end

  @doc """
  Looks up a bearer access token. Returns `{:ok, %Token{}}` or
  `{:error, :token_invalid | :token_expired | :token_revoked}`.
  """
  def authenticate_access("cra_" <> _ = value) do
    case Repo.get_by(Token, token_hash: Keys.sha256(value), kind: "access") do
      nil -> {:error, :token_invalid}
      %Token{revoked_at: %DateTime{}} -> {:error, :token_revoked}
      %Token{} = token -> if expired?(token), do: {:error, :token_expired}, else: {:ok, token}
    end
  end

  def authenticate_access(_), do: {:error, :token_invalid}

  @doc """
  Rotates a refresh token. Returns `{:ok, tokens}` or `{:error, code}` with
  `:refresh_reused` (the family is now revoked), `:token_invalid`,
  `:token_expired` or `:token_revoked`.
  """
  def refresh("crr_" <> _ = value) do
    hash = Keys.sha256(value)

    case Repo.get_by(Token, token_hash: hash, kind: "refresh") do
      nil -> {:error, :token_invalid}
      %Token{account_id: account_id} -> rotate(hash, account_id)
    end
  end

  def refresh(_), do: {:error, :token_invalid}

  defp rotate(hash, account_id) do
    now = DateTime.utc_now()

    consume =
      from t in Token,
        where:
          t.token_hash == ^hash and t.kind == "refresh" and is_nil(t.used_at) and
            is_nil(t.revoked_at) and t.expires_at > ^now,
        select: t

    # Consume and issue in one transaction, under the account share lock: a
    # concurrent reuse blocks on the row until the new pair exists, so its
    # family revocation covers it; an append or recovery in progress finishes
    # first, so a device revoked by it gets no new pair.
    rotated =
      Repo.transaction(fn ->
        lock_account_shared(account_id)

        case Repo.update_all(consume, set: [used_at: now]) do
          {1, [token]} ->
            if device_active?(token.account_id, token.device_id),
              do: issue_pair(token.account_id, token.device_id, token.family_id),
              else: Repo.rollback(:device_revoked)

          {0, _} ->
            Repo.rollback(:not_consumed)
        end
      end)

    case rotated do
      {:ok, tokens} ->
        {:ok, tokens}

      {:error, :device_revoked} ->
        {:error, :token_revoked}

      {:error, :not_consumed} ->
        case Repo.get_by(Token, token_hash: hash, kind: "refresh") do
          nil ->
            {:error, :token_invalid}

          %Token{used_at: %DateTime{}} = token ->
            revoke_families([token.family_id])
            {:error, :refresh_reused}

          %Token{revoked_at: %DateTime{}} ->
            {:error, :token_revoked}

          %Token{} ->
            {:error, :token_expired}
        end
    end
  end

  @doc """
  Takes the account row `FOR SHARE` in the current transaction. Every token
  issuance takes it first; appends and recovery hold the row `FOR UPDATE`, so
  the two serialise. Lock order everywhere: account, devices, tokens.
  """
  def lock_account_shared(account_id) do
    Repo.one(from(a in Account, where: a.id == ^account_id, select: a.id, lock: "FOR SHARE"))
  end

  @doc """
  Issues a pair bound to `device_id` only if the device is still active in
  the account, under the account share lock. Returns `{:ok, tokens}` or
  `{:error, :device_revoked}`.
  """
  def issue_for_device(account_id, device_id, family_id \\ nil) do
    Repo.transaction(fn ->
      lock_account_shared(account_id)

      if device_active?(account_id, device_id),
        do: issue_pair(account_id, device_id, family_id),
        else: Repo.rollback(:device_revoked)
    end)
  end

  defp device_active?(_account_id, nil), do: true

  defp device_active?(account_id, device_id),
    do: Devices.active_in_account?(account_id, device_id)

  @doc """
  Whether the token's device may still act: true for a pre-enrolment token
  (no device yet), otherwise whether the device is active in the token's
  account.
  """
  def device_active?(%Token{account_id: account_id, device_id: device_id}),
    do: device_active?(account_id, device_id)

  @doc "Whether the token row exists and is not revoked."
  def live?(token_id),
    do: Repo.exists?(from t in Token, where: t.id == ^token_id and is_nil(t.revoked_at))

  @doc """
  Binds every token of a pre-enrolment family to `device_id` (5.1). Call it in
  the transaction that inserts the device, holding the account row `FOR
  UPDATE`: a refresh in flight then either ends first, and its new pair is
  bound here, or runs after and issues a bound pair.
  """
  def rebind_family(family_id, device_id), do: rebind_families([family_id], device_id)

  @doc "`rebind_family/2` for several families."
  def rebind_families(family_ids, device_id) do
    Repo.update_all(from(t in Token, where: t.family_id in ^family_ids),
      set: [device_id: device_id]
    )
  end

  @doc "Revokes every token in `family_ids` and closes their sockets. Returns the row count."
  def revoke_families([]), do: 0

  def revoke_families(family_ids) do
    revoke_where(from(t in Token, where: t.family_id in ^family_ids))
  end

  @doc "Revokes every token bound to a device (6.5). Returns the row count."
  def revoke_device(account_id, device_id) do
    revoke_where(
      from(t in Token, where: t.account_id == ^account_id and t.device_id == ^device_id)
    )
  end

  @doc """
  Revokes the device's tokens in every family except `keep_family_id` (5.4:
  issuing by device key assumes the old tokens were lost).
  """
  def revoke_device_except(account_id, device_id, keep_family_id) do
    revoke_where(
      from(t in Token,
        where:
          t.account_id == ^account_id and t.device_id == ^device_id and
            t.family_id != ^keep_family_id
      )
    )
  end

  @doc "Revokes every token of the account except one family. Returns the row count."
  def revoke_account(account_id, except_family_id \\ nil) do
    query = from(t in Token, where: t.account_id == ^account_id)

    query =
      if except_family_id,
        do: where(query, [t], t.family_id != ^except_family_id),
        else: query

    revoke_where(query)
  end

  @doc """
  Revokes every token of the account without closing sockets; returns the
  family ids so the caller can close them once it has told the devices
  (recovery, 5.2).
  """
  def revoke_account_quietly(account_id) do
    now = DateTime.utc_now()

    {_, families} =
      Repo.update_all(
        from(t in Token,
          where: t.account_id == ^account_id and is_nil(t.revoked_at),
          select: t.family_id
        ),
        set: [revoked_at: now]
      )

    Enum.uniq(families)
  end

  @doc "Revokes the pre-enrolment family of `token` (scope this_device before enrolment)."
  def revoke_this_device(%Token{device_id: nil, family_id: family_id}),
    do: revoke_families([family_id])

  def revoke_this_device(%Token{account_id: account_id, device_id: device_id}),
    do: revoke_device(account_id, device_id)

  defp revoke_where(query) do
    now = DateTime.utc_now()
    live = where(query, [t], is_nil(t.revoked_at))
    {count, families} = Repo.update_all(select(live, [t], t.family_id), set: [revoked_at: now])
    families |> Enum.uniq() |> Notify.disconnect_families()
    count
  end

  defp expired?(%Token{expires_at: expires_at}),
    do: DateTime.compare(expires_at, DateTime.utc_now()) != :gt
end
