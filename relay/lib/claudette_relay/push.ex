defmodule ClaudetteRelay.Push do
  @moduledoc """
  Content-free push wakes (PROTOCOL.md 13).

  A device registers its own platform push token over its control socket
  (`push_register`, 13.1). A host asks the relay to wake its account's other
  devices when an agent needs the user (`push_wake`, 13.2). The relay then
  sends each offline, registered, active device of **the same account** a
  push that carries nothing but a wake marker (`Push.Notifications`). It
  never wakes another account's device, so a wake tells nobody outside the
  account that a workspace exists or has activity (17.1).

  Delivery goes through a sender (`Push.Sender`): Pigeon (APNs and FCM) with
  operator credentials, or the in-memory test sender. Without credentials
  the feature is off and reported off (`Capabilities`).
  """

  import Ecto.Query

  alias ClaudetteRelay.{Capabilities, Devices, RateLimit, Repo, Tokens}
  alias ClaudetteRelay.Push.{Config, Sender}
  alias ClaudetteRelay.Realtime.DeviceRegistry
  alias ClaudetteRelay.Schemas.{Account, Device, PushRegistration}

  require Logger

  @tasks ClaudetteRelay.Push.Tasks

  # Advisory lock classes (pg_advisory_xact_lock's first key) for store/2.
  @lock_token 1_132_001
  @lock_account 1_132_002

  # APNs device tokens are hex; FCM registration tokens use base64url
  # characters and ':'. Either way: printable, no spaces, bounded.
  @token_format ~r/\A[A-Za-z0-9_\-:.]{16,4096}\z/

  @doc "Logs once at boot when push is switched on but has no credentials."
  def warn_if_unconfigured do
    switched_on? = Map.get(Application.get_env(:claudette_relay, :features, %{}), :push, false)

    if switched_on? and not Config.configured?() do
      Logger.warning(
        "RELAY_FEATURE_PUSH is on but no APNs or FCM credentials are set; push is reported off"
      )
    end

    :ok
  end

  @doc """
  Children for the application supervisor: the delivery tasks, the test
  sender's table where allowed, and `Push.Supervisor` holding the senders
  (isolated: it never takes the relay down).
  """
  def child_specs do
    [{Task.Supervisor, name: @tasks}] ++
      Sender.test_child_specs() ++
      [{ClaudetteRelay.Push.Supervisor, Sender.child_specs()}]
  end

  @doc """
  13.1: registers, replaces or (with `"platform": null`) removes the calling
  device's push token. Only for itself: the device is the socket's.
  """
  def register(ctx, payload) when is_map(payload) do
    with :ok <- enabled(),
         {:ok, reg} <- parse_registration(payload),
         :ok <- RateLimit.hit(:push_register_device, ctx.device_id) do
      store(ctx, reg)
    end
  end

  def register(_ctx, _payload), do: {:error, :invalid_request}

  defp parse_registration(%{"platform" => nil}), do: {:ok, :remove}

  defp parse_registration(%{"platform" => platform, "token" => token} = p)
       when platform in ["apns", "fcm"] and is_binary(token) do
    environment = Map.get(p, "environment")

    cond do
      platform not in Config.platforms() -> {:error, :feature_disabled}
      not Regex.match?(@token_format, token) -> {:error, :invalid_request}
      platform == "fcm" -> {:ok, %{platform: "fcm", token: token, environment: nil}}
      environment in [nil, "production"] -> {:ok, apns(token, "production")}
      environment == "sandbox" -> {:ok, apns(token, "sandbox")}
      true -> {:error, :invalid_request}
    end
  end

  defp parse_registration(_), do: {:error, :invalid_request}

  defp apns(token, environment), do: %{platform: "apns", token: token, environment: environment}

  defp store(ctx, :remove) do
    Repo.delete_all(from r in PushRegistration, where: r.device_id == ^ctx.device_id)
    {:ok, %{}}
  end

  # Under the account share lock, like token issuance: a revoke append holds
  # the account row FOR UPDATE, so either it commits first and the device is
  # no longer active here, or this commits first and the revoke's
  # `Devices.revoked/2` deletes the row. No registration outlives its device.
  #
  # Registrations of one token, and of one account, are serialised by
  # transaction-scoped advisory locks, so the take-over and the cap below are
  # decided on what is committed and two registrations of one token cannot
  # both insert (the unique index on token_hash).
  defp store(ctx, reg) do
    hash = token_hash(reg.platform, reg.token)
    now = DateTime.utc_now()
    account_id = ctx.account_id

    Repo.transaction(fn ->
      Tokens.lock_account_shared(account_id)

      unless match?(%{account_id: ^account_id}, Devices.active_device(ctx.device_id)),
        do: Repo.rollback(:device_revoked)

      advisory_lock(@lock_token, hash)
      advisory_lock(@lock_account, account_id)
      take_over(hash, ctx)
      within_cap(ctx)

      Repo.insert!(
        %PushRegistration{
          device_id: ctx.device_id,
          account_id: account_id,
          platform: reg.platform,
          token: reg.token,
          token_hash: hash,
          environment: reg.environment,
          inserted_at: now,
          updated_at: now
        },
        on_conflict: {:replace, [:platform, :token, :token_hash, :environment, :updated_at]},
        conflict_target: :device_id
      )
    end)
    |> case do
      {:ok, _} -> {:ok, %{}}
      {:error, code} -> {:error, code}
    end
  rescue
    # Not expected under the token lock; a clean answer rather than a crash.
    Ecto.ConstraintError -> {:error, {:rate_limited, 1}}
  end

  # One registration per platform token. A phone that enrolled again under a
  # new key takes its token over from its old device in the same account. A
  # token held by an active device of another account stays there: only the
  # phone knows its token, so a second account presenting it is refused
  # rather than allowed to take that phone's wakes. Once the old holder is no
  # longer active (revoked, or its account recovered), the token is free.
  defp take_over(hash, ctx) do
    holders =
      Repo.all(
        from r in PushRegistration,
          where: r.token_hash == ^hash and r.device_id != ^ctx.device_id,
          select: {r.device_id, r.account_id}
      )

    for {device_id, account_id} <- holders, account_id != ctx.account_id do
      if match?(%{account_id: ^account_id}, Devices.active_device(device_id)),
        do: Repo.rollback(:unauthorized)
    end

    Repo.delete_all(
      from r in PushRegistration, where: r.token_hash == ^hash and r.device_id != ^ctx.device_id
    )
  end

  # At most `max_registrations_per_account` devices of an account hold a
  # token (PROTOCOL.md 13.1), which also bounds what one wake can send.
  defp within_cap(ctx) do
    others =
      Repo.aggregate(
        from(r in PushRegistration,
          where: r.account_id == ^ctx.account_id and r.device_id != ^ctx.device_id
        ),
        :count
      )

    if others >= max_registrations_per_account(),
      do: Repo.rollback(:too_many_push_registrations)
  end

  @doc "How many devices of one account may hold a push registration."
  def max_registrations_per_account do
    Application.get_env(:claudette_relay, :push_max_registrations_per_account) || 10
  end

  defp advisory_lock(class, key) do
    Repo.query!("SELECT pg_advisory_xact_lock($1::int, $2::int)", [
      class,
      :erlang.phash2(key, 2_147_483_647)
    ])
  end

  @doc """
  13.2: wakes the caller's account's other devices that are offline and
  registered. Replies `{}` whatever was woken: a device over its own wake
  limit is skipped silently.
  """
  def wake(ctx, payload) when is_map(payload) do
    with :ok <- enabled(),
         :ok <- RateLimit.hit(:push_wake_account, ctx.account_id) do
      for reg <- wake_targets(ctx.account_id, ctx.device_id),
          RateLimit.hit(:push_wake_device, reg.device_id) == :ok do
        deliver_async(reg)
      end

      {:ok, %{}}
    end
  end

  def wake(_ctx, _payload), do: {:error, :invalid_request}

  @doc """
  The registrations a wake from `sender` reaches: devices of the sender's
  own account only, active in the account's current log epoch, other than
  the sender, and not online now.
  """
  def wake_targets(account_id, sender_device_id) do
    from(r in PushRegistration,
      join: d in Device,
      on: d.device_id == r.device_id,
      join: a in Account,
      on: a.id == d.account_id and a.log_epoch == d.epoch,
      where:
        r.account_id == ^account_id and d.account_id == ^account_id and
          r.device_id != ^sender_device_id and is_nil(d.revoked_seq) and is_nil(d.revoked_at)
    )
    |> Repo.all()
    |> Enum.reject(&(DeviceRegistry.pids(&1.device_id) != []))
  end

  defp deliver_async(reg) do
    Task.Supervisor.start_child(@tasks, fn -> deliver(reg) end)
  end

  @doc "Sends one wake and drops the registration if the platform says the token is dead."
  def deliver(%PushRegistration{} = reg) do
    case Sender.deliver(reg) do
      :ok ->
        :ok

      {:error, :unregistered} ->
        # Only this token: the device may have registered a new one since.
        Repo.delete_all(
          from r in PushRegistration,
            where: r.device_id == ^reg.device_id and r.token_hash == ^reg.token_hash
        )

        {:error, :unregistered}

      {:error, reason} = error when reason in [:auth, :unavailable, :not_started] ->
        # The relay's own side failed (credentials, the senders stopped):
        # the operator should look.
        Logger.warning("push wake not delivered (#{reg.platform}): #{inspect(reason)}")
        error

      {:error, reason} = error ->
        # The reason is an atom from the platform's answer: no token, no
        # credentials, no identifiers.
        Logger.info("push wake not delivered (#{reg.platform}): #{inspect(reason)}")
        error
    end
  end

  @doc "Deletes the push registrations of these devices (revocation, recovery)."
  def delete_for_devices(device_ids) when is_list(device_ids) do
    {count, _} =
      Repo.delete_all(from r in PushRegistration, where: r.device_id in ^device_ids)

    count
  end

  @doc "Deletes registrations whose device is no longer active (sweeper)."
  def sweep_inactive do
    active =
      from d in Device,
        join: a in Account,
        on: a.id == d.account_id and a.log_epoch == d.epoch,
        where: is_nil(d.revoked_seq) and is_nil(d.revoked_at),
        select: d.device_id

    {count, _} =
      Repo.delete_all(from r in PushRegistration, where: r.device_id not in subquery(active))

    count
  end

  @doc "The registration of a device, if any."
  def registration(device_id), do: Repo.get(PushRegistration, device_id)

  defp enabled, do: if(Capabilities.enabled?(:push), do: :ok, else: {:error, :feature_disabled})

  defp token_hash(platform, token), do: :crypto.hash(:sha256, [platform, 0, token])
end
