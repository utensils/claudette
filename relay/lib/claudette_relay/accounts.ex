defmodule ClaudetteRelay.Accounts do
  @moduledoc """
  Accounts and invite-code sign-in (PROTOCOL.md 5.1, 5.2). OIDC sign-in lives
  in `ClaudetteRelay.Oidc`; device-signed token operations in
  `ClaudetteRelay.TokenOps`.
  """

  import Ecto.Query

  alias ClaudetteRelay.{Devices, Repo, Tokens}
  alias ClaudetteRelay.Protocol.{Encoding, Keys}
  alias ClaudetteRelay.Realtime.Notify
  alias ClaudetteRelay.Schemas.{Account, Invite}

  @crockford ~c"0123456789ABCDEFGHJKMNPQRSTVWXYZ"

  @doc "Fetches an account by id."
  def get(account_id), do: Repo.get(Account, account_id)

  @doc """
  Normalises a typed Crockford base32 code (5.2): strips hyphens and spaces,
  upper-cases, maps `O` to `0` and `I`, `L` to `1`, and drops `U`. Returns
  `{:ok, code}` when the result has `len` characters of the alphabet.
  """
  def normalize_code(code, len) when is_binary(code) do
    normalized =
      code
      |> String.upcase()
      |> String.replace(["-", " ", "U"], "")
      |> String.replace("O", "0")
      |> String.replace(["I", "L"], "1")

    if String.length(normalized) == len and
         Enum.all?(String.to_charlist(normalized), &(&1 in @crockford)),
       do: {:ok, normalized},
       else: :error
  end

  def normalize_code(_code, _len), do: :error

  @doc "`n` random Crockford base32 characters (5 bits each)."
  def random_code(chars) do
    bits = chars * 5
    <<value::size(^bits), _::bitstring>> = Keys.random(div(bits + 7, 8))
    for <<(c::5 <- <<value::size(bits)>>)>>, into: "", do: <<Enum.at(@crockford, c)>>
  end

  @doc "Groups a code in fours for display: `XXXX-XXXX-XXXX-XXXX`."
  def group_code(code),
    do: code |> String.graphemes() |> Enum.chunk_every(4) |> Enum.map_join("-", &Enum.join/1)

  @doc """
  Creates an invite code (5.2). Options: `:uses` (default 1), `:expires_in`
  seconds (default 7 days), `:recover` (an account id: a recovery code).
  Returns `{:ok, grouped_code}`. The code is shown once; only its hash is kept.
  """
  def create_invite(opts \\ []) do
    uses = Keyword.get(opts, :uses, 1)
    expires_in = Keyword.get(opts, :expires_in, 7 * 86_400)
    recover = Keyword.get(opts, :recover)

    cond do
      not (is_integer(uses) and uses > 0) ->
        {:error, :invalid_uses}

      not (is_integer(expires_in) and expires_in > 0) ->
        {:error, :invalid_expiry}

      recover && is_nil(get(recover)) ->
        {:error, :unknown_account}

      true ->
        code = random_code(16)

        Repo.insert!(%Invite{
          id: Encoding.new_id(),
          code_hash: Keys.sha256(code),
          uses_left: uses,
          expires_at: DateTime.add(DateTime.utc_now(), expires_in, :second),
          recover_account_id: recover,
          inserted_at: DateTime.utc_now()
        })

        {:ok, group_code(code)}
    end
  end

  @doc """
  Redeems an invite code (5.2). A plain code creates a new account; a recovery
  code starts a new device log for its account. Returns
  `{:ok, %{tokens, account}}` or `{:error, :invalid_invite | :invite_expired | :invalid_request}`.
  """
  def redeem_invite(code, display_name) do
    with {:ok, code} <- normalize_code(code, 16) |> or_error(:invalid_invite),
         hash = Keys.sha256(code),
         :ok <- check_name(hash, display_name),
         {:ok, invite} <- take_invite(hash) do
      if invite.recover_account_id,
        do: recover(invite.recover_account_id),
        else: create_account(display_name)
    end
  end

  # A plain invite needs a valid display name; check it before the code is
  # used up. Unknown codes go on to take_invite, which counts the failure.
  defp check_name(hash, display_name) do
    cond do
      valid_display_name?(display_name) ->
        :ok

      match?(%Invite{recover_account_id: nil}, Repo.get_by(Invite, code_hash: hash)) ->
        {:error, :invalid_request}

      true ->
        :ok
    end
  end

  defp or_error(:error, code), do: {:error, code}
  defp or_error(ok, _code), do: ok

  # One use, atomically: a conditional decrement that only one of two racing
  # redeems of a single-use code can win.
  defp take_invite(hash) do
    now = DateTime.utc_now()

    query =
      from i in Invite,
        where: i.code_hash == ^hash and i.uses_left > 0 and i.expires_at > ^now,
        select: i

    case Repo.update_all(query, inc: [uses_left: -1]) do
      {1, [invite]} ->
        {:ok, invite}

      {0, _} ->
        case Repo.get_by(Invite, code_hash: hash) do
          %Invite{uses_left: left} = invite when left > 0 ->
            if DateTime.compare(invite.expires_at, now) != :gt,
              do: {:error, :invite_expired},
              else: {:error, :invalid_invite}

          _ ->
            {:error, :invalid_invite}
        end
    end
  end

  @doc "Validates a display name: 1 to 64 bytes of UTF-8 (5.1)."
  def valid_display_name?(name),
    do: is_binary(name) and byte_size(name) in 1..64 and String.valid?(name)

  defp create_account(display_name) do
    if valid_display_name?(display_name) do
      account = insert_account(display_name)
      tokens = Tokens.issue_pair(account.id, nil)
      {:ok, %{tokens: tokens, account: account_json(account, true)}}
    else
      {:error, :invalid_request}
    end
  end

  @doc "Inserts a new account."
  def insert_account(display_name, oidc \\ %{}) do
    now = DateTime.utc_now()

    Repo.insert!(%Account{
      id: Encoding.new_id(),
      display_name: display_name,
      oidc_iss: oidc[:iss],
      oidc_sub: oidc[:sub],
      inserted_at: now,
      updated_at: now
    })
  end

  @doc """
  Recovery (5.2): archive the old log, revoke every device and every token,
  and return a fresh pre-enrolment pair for a new root.
  """
  def recover(account_id) do
    # Everything under the account lock, tokens included, so a refresh or
    # token-op in flight either finishes first (and is revoked here) or runs
    # after and finds its device and token revoked.
    {:ok, {account, device_ids, families}} =
      Repo.transaction(fn ->
        account = Repo.one!(from a in Account, where: a.id == ^account_id, lock: "FOR UPDATE")
        device_ids = Devices.account_device_ids(account_id)
        now = DateTime.utc_now()

        Repo.update_all(
          from(d in ClaudetteRelay.Schemas.Device,
            where: d.account_id == ^account_id and is_nil(d.revoked_at)
          ),
          set: [revoked_at: now, updated_at: now]
        )

        account =
          account
          |> Ecto.Changeset.change(log_epoch: account.log_epoch + 1, updated_at: now)
          |> Repo.update!()

        {account, device_ids, Tokens.revoke_account_quietly(account_id)}
      end)

    # Devices hear device_revoked before their sockets close (4010).
    Devices.revoked(account_id, device_ids)
    Notify.disconnect_families(families)
    tokens = Tokens.issue_pair(account_id, nil)
    {:ok, %{tokens: tokens, account: account_json(account, false)}}
  end

  @doc "The `account` JSON object of sign-in responses."
  def account_json(%Account{} = a, created?),
    do: %{account_id: a.id, display_name: a.display_name, created: created?}
end
