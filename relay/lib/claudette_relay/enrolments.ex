defmodule ClaudetteRelay.Enrolments do
  @moduledoc """
  Enrolment of new devices (PROTOCOL.md 6.4): tickets, ticket redemption,
  sign-in enrolment, approval by an enrolled device, and the new device's poll.

  Every exactly-once step is one conditional `UPDATE`: consuming a ticket,
  the first approval of an enrolment, and handing out the approved tokens.
  """

  import Ecto.Query

  alias ClaudetteRelay.{Accounts, Config, Devices, RateLimit, Repo, Tokens}
  alias ClaudetteRelay.Protocol.{Encoding, Keys, Layouts}
  alias ClaudetteRelay.Realtime.Notify
  alias ClaudetteRelay.Schemas.{Account, EnrolTicket, Enrolment, Token}

  ## Tickets

  @doc """
  Creates a ticket for `creator` (an active device of `account_id`). Returns
  the `enrol_ticket_create` reply or `{:error, code}`.
  """
  def create_ticket(account_id, creator, kind) when kind in ["device", "server"] do
    now = DateTime.utc_now()

    open =
      Repo.aggregate(
        from(t in EnrolTicket,
          where:
            t.account_id == ^account_id and is_nil(t.consumed_at) and is_nil(t.revoked_at) and
              t.expires_at > ^now
        ),
        :count
      )

    with :ok <- RateLimit.hit(:enrol_ticket_create_account, account_id),
         :ok <-
           if(open < Config.policy(:open_tickets_per_account),
             do: :ok,
             else: {:error, :too_many_tickets}
           ) do
      ttl =
        Config.timeout(if kind == "device", do: :ticket_device_ttl_s, else: :ticket_server_ttl_s)

      code = Accounts.random_code(12)
      secret = Keys.random(32)
      id = Encoding.new_id()

      Repo.insert!(%EnrolTicket{
        id: id,
        account_id: account_id,
        creator_device_id: creator,
        kind: kind,
        code_hash: Keys.sha256(code),
        secret_hash: Keys.sha256(secret),
        expires_at: DateTime.add(now, ttl, :second),
        inserted_at: now
      })

      {:ok,
       %{
         ticket_id: id,
         code: Accounts.group_code(code),
         secret: Encoding.b64(secret),
         expires_in: ttl
       }}
    end
  end

  def create_ticket(_account_id, _creator, _kind), do: {:error, :invalid_request}

  @doc "Revokes an open ticket of the account."
  def revoke_ticket(account_id, ticket_id) do
    with {:ok, _} <- Ecto.UUID.cast(ticket_id) |> ok_or(:invalid_request) do
      Repo.update_all(
        from(t in EnrolTicket,
          where: t.id == ^ticket_id and t.account_id == ^account_id and is_nil(t.revoked_at)
        ),
        set: [revoked_at: DateTime.utc_now()]
      )

      :ok
    end
  end

  ## Redemption by the new device

  @doc """
  Redeems a ticket with a signed enrolment request (no token). `ip` is the
  client address for the failed-code limit.
  """
  def redeem(params, ip) do
    with :ok <- RateLimit.code_block(ip),
         {:ok, ticket_key, ticket_hash} <- ticket_key(params),
         {:ok, device} <- parse_device(params["device"]),
         {:ok, req} <- parse_request(params, device),
         :ok <- check_request(req, device, <<0::128>>, ticket_hash),
         :ok <-
           if(Devices.known_device?(device.device_id), do: {:error, :device_known}, else: :ok),
         {:ok, ticket} <- consume_ticket(ticket_key, ip) do
      {enrolment, _} =
        created =
        insert_enrolment(ticket.account_id, "ticket", device, req,
          ticket_id: ticket.id,
          approver: ticket.creator_device_id
        )

      Notify.device(ticket.creator_device_id, "enrol_request", enrol_request_payload(enrolment))
      {:ok, created_reply(created)}
    end
  end

  # Exactly one of code or secret. Returns the lookup key and the hash the
  # request must carry: SHA-256 of the canonical code, or of the secret's raw
  # bytes.
  defp ticket_key(%{"code" => code} = params)
       when is_binary(code) and not is_map_key(params, "secret") do
    case Accounts.normalize_code(code, 12) do
      # The request signs the hash of the canonical code, however it was typed.
      {:ok, canonical} -> {:ok, {:code, Keys.sha256(canonical)}, Keys.sha256(canonical)}
      :error -> {:error, :invalid_ticket}
    end
  end

  defp ticket_key(%{"secret" => secret} = params) when not is_map_key(params, "code") do
    case Encoding.decode_b64(secret, 32) do
      {:ok, raw} -> {:ok, {:secret, Keys.sha256(raw)}, Keys.sha256(raw)}
      :error -> {:error, :invalid_ticket}
    end
  end

  defp ticket_key(_), do: {:error, :invalid_request}

  defp consume_ticket({field, hash}, ip) do
    now = DateTime.utc_now()
    field = if field == :code, do: :code_hash, else: :secret_hash

    query =
      from t in EnrolTicket,
        where:
          field(t, ^field) == ^hash and is_nil(t.consumed_at) and is_nil(t.revoked_at) and
            t.expires_at > ^now,
        select: t

    case Repo.update_all(query, set: [consumed_at: now]) do
      {1, [ticket]} ->
        {:ok, ticket}

      {0, _} ->
        RateLimit.code_failed(ip)

        case Repo.one(from t in EnrolTicket, where: field(t, ^field) == ^hash) do
          %EnrolTicket{consumed_at: nil, revoked_at: nil} -> {:error, :ticket_expired}
          _ -> {:error, :invalid_ticket}
        end
    end
  end

  ## Sign-in enrolment (pre-enrolment token)

  @doc "Creates a sign-in enrolment for the token's account (6.4)."
  def create_signin(%Token{device_id: nil} = token, params) do
    account_id = token.account_id
    now = DateTime.utc_now()

    open =
      Repo.aggregate(
        from(e in Enrolment,
          where:
            e.account_id == ^account_id and e.via == "sign_in" and e.status == "pending" and
              e.expires_at > ^now
        ),
        :count
      )

    with {:ok, account_bin} <- Encoding.uuid_to_bin(account_id) |> ok_or(:invalid_request),
         {:ok, device} <- parse_device(params["device"]),
         {:ok, req} <- parse_request(params, device),
         :ok <- check_request(req, device, account_bin, <<0::256>>),
         :ok <- if(Devices.head(account_id), do: :ok, else: {:error, :invalid_request}),
         :ok <-
           if(Devices.known_device?(device.device_id), do: {:error, :device_known}, else: :ok),
         :ok <-
           if(open < Config.policy(:open_signin_enrolments_per_account),
             do: :ok,
             else: {:error, {:rate_limited, Config.timeout(:enrolment_ttl_s)}}
           ),
         :ok <- RateLimit.hit(:signin_enrolment_account, account_id),
         {:ok, created} <- insert_signin(token, device, req) do
      {enrolment, _} = created
      payload = enrol_request_payload(enrolment)

      Enum.each(
        Devices.active_device_ids(account_id),
        &Notify.device(&1, "enrol_request", payload)
      )

      {:ok, created_reply(created)}
    end
  end

  def create_signin(%Token{}, _params), do: {:error, :invalid_request}

  # An approval binds the token families of the device's sign-in enrolments
  # (`signin_families/2`). Under the account lock, this one is either inserted
  # before that and seen by it, or finds the device known.
  #
  # A request is taken once. It is pushed to every active device of the
  # account and does not name the poster's tokens, so any of them could post
  # it again with a pre-enrolment token of its own and have that bound to the
  # new device. The lock conflicts with itself, so copies run one by one.
  defp insert_signin(token, device, req) do
    Repo.transaction(fn ->
      Repo.one(
        from a in Account,
          where: a.id == ^token.account_id,
          select: a.id,
          lock: "FOR NO KEY UPDATE"
      )

      if Devices.known_device?(device.device_id), do: Repo.rollback(:device_known)

      if request_taken?(token.account_id, device.device_id, req.raw),
        do: Repo.rollback(:invalid_request)

      insert_enrolment(token.account_id, "sign_in", device, req, pre_family: token.family_id)
    end)
  end

  # The rows are the record of it, so none may go while its request is still
  # fresh: `clock_skew_s` allows a request at most twice that long, and a row
  # goes at its expiry (`enrolment_ttl_s`), or once its device is known.
  defp request_taken?(account_id, device_id, request) do
    Repo.exists?(
      from e in Enrolment,
        where: e.account_id == ^account_id and e.device_id == ^device_id and e.request == ^request
    )
  end

  ## Shared parsing

  defp parse_device(%{} = d) do
    with {:ok, device_id} <- Encoding.decode_b64(d["device_id"], 32),
         {:ok, x_pub} <- Encoding.decode_b64(d["x25519_pub"], 32),
         {:ok, binding} <- Encoding.decode_b64(d["binding_sig"], 64),
         {:ok, kind} <- Layouts.device_kind_byte(d["device_kind"]),
         true <-
           is_binary(d["name"]) and byte_size(d["name"]) in 1..64 and String.valid?(d["name"]) do
      cond do
        Keys.weak_ed25519?(device_id) or Keys.weak_x25519?(x_pub) ->
          {:error, :signature_invalid}

        not Keys.verify(Layouts.x25519_binding(device_id, x_pub), binding, device_id) ->
          {:error, :signature_invalid}

        true ->
          {:ok,
           %{
             device_id: device_id,
             x25519_pub: x_pub,
             binding_sig: binding,
             device_kind: kind,
             name: d["name"]
           }}
      end
    else
      _ -> {:error, :invalid_request}
    end
  end

  defp parse_device(_), do: {:error, :invalid_request}

  defp parse_request(params, device) do
    with {:ok, request} <- Encoding.decode_b64(params["request"]),
         {:ok, sig} <- Encoding.decode_b64(params["signature"], 64),
         {:ok, parsed} <- Layouts.parse_enrol_request(request) do
      if Keys.verify(request, sig, device.device_id),
        do: {:ok, Map.merge(parsed, %{raw: request, signature: sig})},
        else: {:error, :signature_invalid}
    else
      _ -> {:error, :invalid_request}
    end
  end

  defp check_request(req, device, account_bin, ticket_hash) do
    skew_ms = Config.timeout(:clock_skew_s) * 1000

    cond do
      req.origin != Config.origin() ->
        {:error, :signature_invalid}

      req.device_id != device.device_id or req.x25519_pub != device.x25519_pub ->
        {:error, :signature_invalid}

      req.account_id != account_bin or req.ticket_hash != ticket_hash ->
        {:error, :signature_invalid}

      abs(req.issued_at - System.system_time(:millisecond)) > skew_ms ->
        {:error, :clock_skew}

      true ->
        :ok
    end
  end

  defp insert_enrolment(account_id, via, device, req, opts) do
    now = DateTime.utc_now()
    poll_secret = Keys.random(32)

    enrolment =
      Repo.insert!(%Enrolment{
        id: Encoding.new_id(),
        account_id: account_id,
        via: via,
        ticket_id: opts[:ticket_id],
        approver_device_id: opts[:approver],
        pre_token_family_id: opts[:pre_family],
        device_id: device.device_id,
        x25519_pub: device.x25519_pub,
        binding_sig: device.binding_sig,
        device_kind: device.device_kind,
        name: device.name,
        request: req.raw,
        signature: req.signature,
        poll_secret_hash: Keys.sha256(poll_secret),
        status: "pending",
        expires_at: DateTime.add(now, Config.timeout(:enrolment_ttl_s), :second),
        inserted_at: now,
        updated_at: now
      })

    {enrolment, poll_secret}
  end

  defp created_reply({enrolment, poll_secret}),
    do: %{
      enrolment_id: enrolment.id,
      poll_secret: Encoding.b64(poll_secret),
      expires_in: Config.timeout(:enrolment_ttl_s)
    }

  defp enrol_request_payload(%Enrolment{} = e) do
    %{
      enrolment_id: e.id,
      via: e.via,
      device: %{
        device_id: Encoding.b64(e.device_id),
        x25519_pub: Encoding.b64(e.x25519_pub),
        binding_sig: Encoding.b64(e.binding_sig),
        device_kind: Layouts.device_kind_name(e.device_kind),
        name: e.name
      },
      request: Encoding.b64(e.request),
      signature: Encoding.b64(e.signature),
      expires_in: max(DateTime.diff(e.expires_at, DateTime.utc_now()), 0)
    }
    |> then(fn p -> if e.ticket_id, do: Map.put(p, :ticket_id, e.ticket_id), else: p end)
  end

  ## Approval by an enrolled device

  @doc """
  Approves an enrolment with the add record signed by `approver` (6.4). The
  first approval wins; later ones get `enrolment_closed`.
  """
  def approve(account_id, approver, enrolment_id, entry) do
    with {:ok, enrolment} <- open_enrolment(account_id, approver, enrolment_id) do
      check = fn parsed ->
        if parsed.subject == enrolment.device_id and parsed.x25519_pub == enrolment.x25519_pub and
             parsed.binding_sig == enrolment.binding_sig and parsed.signer == approver,
           do: :ok,
           else: {:error, :enrolment_mismatch}
      end

      claim = fn _parsed ->
        now = DateTime.utc_now()

        query =
          from e in Enrolment,
            where: e.id == ^enrolment.id and e.status == "pending" and e.expires_at > ^now

        case Repo.update_all(query, set: [status: "approved", updated_at: now]) do
          {1, _} -> :ok
          {0, _} -> {:error, :enrolment_closed}
        end
      end

      # With the device row, not after it: a pair left without a device would
      # outlive the device's revocation.
      bind = fn _parsed ->
        account_id |> signin_families(enrolment) |> Tokens.rebind_families(enrolment.device_id)
        :ok
      end

      with {:ok, result} <-
             Devices.append(account_id, entry,
               only: :add,
               check: check,
               before_insert: claim,
               after_insert: bind
             ) do
        Devices.after_append(account_id, result)
        close_elsewhere(enrolment, approver, "approved_elsewhere")
        {:ok, %{head: result.head}}
      end
    end
  end

  # The families this device signed in with: the approved enrolment's, and
  # those of its other sign-in enrolments. Each was the first to post a
  # request signed by the device's key (`insert_signin/3`).
  defp signin_families(account_id, %Enrolment{device_id: device_id}) do
    Repo.all(
      from e in Enrolment,
        where:
          e.account_id == ^account_id and e.device_id == ^device_id and
            not is_nil(e.pre_token_family_id),
        select: e.pre_token_family_id
    )
  end

  @doc "Denies an open enrolment."
  def deny(account_id, approver, enrolment_id) do
    with {:ok, enrolment} <- open_enrolment(account_id, approver, enrolment_id) do
      now = DateTime.utc_now()

      case Repo.update_all(
             from(e in Enrolment, where: e.id == ^enrolment.id and e.status == "pending"),
             set: [status: "denied", updated_at: now]
           ) do
        {1, _} ->
          close_elsewhere(enrolment, approver, "denied")
          :ok

        {0, _} ->
          {:error, :enrolment_closed}
      end
    end
  end

  defp open_enrolment(account_id, approver, enrolment_id) do
    with {:ok, _} <- Ecto.UUID.cast(enrolment_id) |> ok_or(:invalid_request) do
      case Repo.get(Enrolment, enrolment_id) do
        %Enrolment{account_id: ^account_id} = e ->
          cond do
            e.via == "ticket" and e.approver_device_id != approver ->
              {:error, :enrolment_mismatch}

            e.status != "pending" ->
              {:error, :enrolment_closed}

            DateTime.compare(e.expires_at, DateTime.utc_now()) != :gt ->
              {:error, :enrolment_expired}

            true ->
              {:ok, e}
          end

        _ ->
          {:error, :enrolment_expired}
      end
    end
  end

  defp close_elsewhere(%Enrolment{via: "sign_in"} = e, approver, reason) do
    payload = %{enrolment_id: e.id, reason: reason}

    for device_id <- Devices.active_device_ids(e.account_id),
        device_id != approver,
        do: Notify.device(device_id, "enrol_closed", payload)

    :ok
  end

  defp close_elsewhere(_enrolment, _approver, _reason), do: :ok

  ## Poll by the new device

  @doc """
  The new device's poll (6.4). `approved` and its tokens are returned exactly
  once; the enrolment is then deleted.
  """
  def poll(enrolment_id, poll_secret) do
    with {:ok, _} <- Ecto.UUID.cast(enrolment_id) |> ok_or(:enrolment_expired),
         {:ok, secret} <- Encoding.decode_b64(poll_secret, 32) |> ok_or(:enrolment_expired),
         %Enrolment{} = e <- Repo.get(Enrolment, enrolment_id) || {:error, :enrolment_expired},
         true <-
           Plug.Crypto.secure_compare(e.poll_secret_hash, Keys.sha256(secret)) ||
             {:error, :enrolment_expired} do
      cond do
        e.status == "approved" ->
          deliver(e)

        e.status == "denied" and DateTime.compare(e.expires_at, DateTime.utc_now()) == :gt ->
          # Kept until it expires (`request_taken?/3`).
          {:ok, %{status: "denied"}}

        DateTime.compare(e.expires_at, DateTime.utc_now()) != :gt ->
          delete_then(e, {:error, :enrolment_expired})

        true ->
          {:ok, %{status: "pending"}}
      end
    end
  end

  defp deliver(e) do
    case Repo.delete_all(from x in Enrolment, where: x.id == ^e.id and x.status == "approved") do
      {1, _} ->
        # The device may have been revoked (or the account recovered) since
        # the approval: then there is nothing to deliver.
        case Tokens.issue_for_device(e.account_id, e.device_id) do
          {:ok, tokens} ->
            {:ok, %{status: "approved", tokens: tokens, log: Devices.entries(e.account_id)}}

          {:error, :device_revoked} ->
            {:error, :enrolment_expired}
        end

      {0, _} ->
        {:error, :enrolment_expired}
    end
  end

  defp delete_then(e, result) do
    Repo.delete_all(from x in Enrolment, where: x.id == ^e.id)
    result
  end

  defp ok_or({:ok, _} = ok, _code), do: ok
  defp ok_or(:error, code), do: {:error, code}
end
