defmodule ClaudetteRelay.Teams do
  @moduledoc """
  Teams, team device sharing and invites (PROTOCOL.md 12).

  Teams are for visibility and reachability only. The relay stores who is in
  which team and which devices their owners show to it; it never stores or
  enforces roles (B12). Each team has an owner account, the only one that may
  rename it or remove members; that is membership administration on the
  relay, not a host role.

  `ClaudetteRelayWeb.DeviceChannel` calls `dispatch/3` with the socket's
  identity `ctx = %{account_id, account_bin, device_id}`; every event returns
  `{:ok, reply}` or `{:error, code}`, where `code` is anything
  `ClaudetteRelayWeb.Errors.channel/1` takes.

  Locking:

    * Membership changes (create, redeem, leave, remove), invite creation and
      rename take the team row `FOR UPDATE`, so they are serialised per team.
    * Create and redeem, which add a membership for the caller, first take the
      caller's account row `FOR NO KEY UPDATE`, so `teams_per_account` is
      exact. Order: account, then team. That mode conflicts with appends and
      recovery (`FOR UPDATE`) and token issuance (`FOR SHARE`), none of which
      touch team tables, and not with the `KEY SHARE` that foreign keys take,
      so no cycle forms.
    * `set_shared` and `decline_invite` take no team lock. A share insert
      needs the membership row through its foreign key (a racing removal
      either cascades it away or makes it fail), and a decline is one
      conditional `UPDATE` that loses cleanly to a redeem.
    * No transaction that holds an account lock for a log append, a recovery
      or a token issuance touches team tables.
  """

  import Ecto.Query

  alias ClaudetteRelay.{Accounts, Capabilities, Config, Devices, RateLimit, Repo}
  alias ClaudetteRelay.Protocol.{Encoding, Keys, Layouts}
  alias ClaudetteRelay.Realtime.Notify

  alias ClaudetteRelay.Schemas.{
    Account,
    Device,
    LogEntry,
    Team,
    TeamInvite,
    TeamMember,
    TeamSharedDevice
  }

  ## Internal topics (never joined by clients)

  @doc "Every team channel of `account_id` on `team_id` stops when a message arrives here."
  def member_topic(team_id, account_id), do: "internal:team_member:#{team_id}:#{account_id}"

  @doc "The team channel of `device_id` re-reads whether it is shared when a message arrives here."
  def share_topic(team_id, device_id),
    do: "internal:team_share:#{team_id}:" <> Encoding.b64(device_id)

  @doc "Whether teams are switched on and implemented (3.2)."
  def enabled?, do: Capabilities.enabled?(:teams)

  ## Reads used by other contexts

  @doc "Whether `account_id` is a member of `team_id`."
  def member?(team_id, account_id) do
    Repo.exists?(
      from m in TeamMember, where: m.team_id == ^team_id and m.account_id == ^account_id
    )
  end

  @doc "Whether the active device `device_id` is shared with `team_id`."
  def shared?(team_id, device_id) do
    Repo.exists?(
      from s in TeamSharedDevice,
        join: d in subquery(active_devices()),
        on: d.device_id == s.device_id and d.account_id == s.account_id,
        where: s.team_id == ^team_id and s.device_id == ^device_id
    )
  end

  @doc """
  8.2: whether a device of `guest_account` may reach `host_device` through a
  team, that is the guest's account is a member of a team the host device is
  shared with. Same-account reachability is the caller's.
  """
  def reachable?(guest_account, host_device) do
    enabled?() and
      Repo.exists?(
        from s in TeamSharedDevice,
          join: m in TeamMember,
          on: m.team_id == s.team_id and m.account_id == ^guest_account,
          where: s.device_id == ^host_device
      )
  end

  @doc "6.6: whether two accounts are members of a common team."
  def share_team?(account_a, account_b) do
    enabled?() and
      Repo.exists?(
        from m1 in TeamMember,
          join: m2 in TeamMember,
          on: m2.team_id == m1.team_id,
          where: m1.account_id == ^account_a and m2.account_id == ^account_b
      )
  end

  ## Events on device:<id> (12.2)

  @limits %{
    "team_create" => :team_create_account,
    "team_invite_create" => :team_invite_create_account,
    "team_invite_redeem" => :team_invite_redeem_device
  }

  @doc "Runs one `team_*` event for the socket's device."
  def dispatch(event, ctx, payload) do
    with :ok <- if(enabled?(), do: :ok, else: {:error, :feature_disabled}),
         :ok <- rate_limit(event, ctx) do
      handle(event, ctx, payload)
    end
  end

  defp rate_limit(event, ctx) do
    case Map.get(@limits, event, :team_action_device) do
      :team_create_account -> RateLimit.hit(:team_create_account, ctx.account_id)
      :team_invite_create_account -> RateLimit.hit(:team_invite_create_account, ctx.account_id)
      name -> RateLimit.hit(name, ctx.device_id)
    end
  end

  defp handle("team_create", ctx, %{"name" => name}), do: create(ctx, name)
  defp handle("team_rename", ctx, %{"team_id" => t, "name" => name}), do: rename(ctx, t, name)
  defp handle("team_leave", ctx, %{"team_id" => t}), do: leave(ctx, t)

  defp handle("team_remove_member", ctx, %{"team_id" => t, "account_id" => a}),
    do: remove_member(ctx, t, a)

  defp handle("team_share_device", ctx, %{"team_id" => t, "shared" => shared})
       when is_boolean(shared),
       do: share_device(ctx, t, shared)

  defp handle("team_list", ctx, _payload), do: list(ctx)
  defp handle("team_invite_create", ctx, payload), do: create_invite(ctx, payload)
  defp handle("team_invite_redeem", ctx, payload), do: redeem_invite(ctx, payload)
  defp handle("team_invite_decline", ctx, %{"invite_id" => id}), do: decline_invite(ctx, id)
  defp handle(_event, _ctx, _payload), do: {:error, :invalid_request}

  ## Teams

  defp create(ctx, name) do
    with :ok <- check(valid_name?(name), :invalid_request) do
      now = DateTime.utc_now()
      team_id = Encoding.new_id()

      result =
        Repo.transaction(fn ->
          lock_account(ctx.account_id)

          if team_count(ctx.account_id) >= Config.policy(:teams_per_account),
            do: Repo.rollback(:too_many_teams)

          Repo.insert!(%Team{
            id: team_id,
            name: name,
            created_by_account_id: ctx.account_id,
            owner_account_id: ctx.account_id,
            inserted_at: now,
            updated_at: now
          })

          Repo.insert!(%TeamMember{team_id: team_id, account_id: ctx.account_id, joined_at: now})
        end)

      with {:ok, _} <- result, do: {:ok, %{team_id: team_id}}
    end
  end

  defp rename(ctx, team_id, name) do
    with :ok <- check(valid_name?(name), :invalid_request),
         {:ok, team_id} <- cast_id(team_id) do
      result =
        Repo.transaction(fn ->
          team = lock_team(team_id)

          cond do
            is_nil(team) or not member?(team_id, ctx.account_id) -> Repo.rollback(:unauthorized)
            team.owner_account_id != ctx.account_id -> Repo.rollback(:unauthorized)
            true -> team |> Ecto.Changeset.change(name: name) |> Repo.update!()
          end
        end)

      with {:ok, _team} <- result do
        notify_members(team_id, "team_renamed", %{team_id: team_id, name: name})
        {:ok, %{}}
      end
    end
  end

  defp leave(ctx, team_id) do
    with {:ok, team_id} <- cast_id(team_id),
         {:ok, owner} <- drop_member(team_id, ctx.account_id, fn _team -> :ok end, :left) do
      after_drop(team_id, ctx.account_id, "left", owner)
      {:ok, %{}}
    end
  end

  defp remove_member(ctx, team_id, account_id) do
    with {:ok, team_id} <- cast_id(team_id),
         {:ok, account_id} <- cast_id(account_id, :invalid_request),
         :ok <- check(account_id != ctx.account_id, :invalid_request),
         owner_only = fn team ->
           if team.owner_account_id == ctx.account_id and member?(team_id, ctx.account_id),
             do: :ok,
             else: {:error, :unauthorized}
         end,
         {:ok, owner} <- drop_member(team_id, account_id, owner_only, :removed) do
      after_drop(team_id, account_id, "removed", owner)
      {:ok, %{}}
    end
  end

  # Deletes one membership under the team lock. The cascade drops the
  # member's shared devices and the invites it created; unused invites
  # addressed to the member go too. On a removal every unused link invite of
  # the team goes as well, since the removed member may hold another
  # member's link. An owner who leaves hands the team to the longest-standing
  # member; the last member to leave deletes it. Returns the owner after the
  # change, or nil when the team was deleted.
  defp drop_member(team_id, account_id, authorize, why) do
    Repo.transaction(fn ->
      team = lock_team(team_id) || Repo.rollback(:unauthorized)

      with :ok <- authorize.(team),
           {1, _} <-
             Repo.delete_all(
               from m in TeamMember, where: m.team_id == ^team_id and m.account_id == ^account_id
             ) do
        # Only unexpired rows: expired ones are the sweeper's, which keeps
        # them for invite_expired (and so the two never race over a row).
        now = DateTime.utc_now()

        Repo.delete_all(
          from i in TeamInvite,
            where:
              i.team_id == ^team_id and i.target_account_id == ^account_id and is_nil(i.used_at) and
                i.expires_at > ^now
        )

        if why == :removed do
          Repo.delete_all(
            from i in TeamInvite,
              where:
                i.team_id == ^team_id and is_nil(i.target_account_id) and is_nil(i.used_at) and
                  i.expires_at > ^now
          )
        end

        next_owner(team, account_id)
      else
        {:error, code} -> Repo.rollback(code)
        {0, _} -> Repo.rollback(:unauthorized)
      end
    end)
  end

  defp next_owner(%Team{owner_account_id: owner} = team, leaving) when owner == leaving do
    successor =
      Repo.one(
        from m in TeamMember,
          where: m.team_id == ^team.id,
          order_by: [asc: m.joined_at, asc: m.account_id],
          limit: 1,
          select: m.account_id
      )

    if successor do
      team |> Ecto.Changeset.change(owner_account_id: successor) |> Repo.update!()
      successor
    else
      Repo.delete!(team)
      nil
    end
  end

  defp next_owner(team, _leaving), do: team.owner_account_id

  # After the commit: end the former member's team channels at once, then
  # tell everyone, the former member included.
  # `owner_account_id` is the owner after the change (null once the team is
  # gone), so a hand-over reaches the new owner and every client.
  defp after_drop(team_id, account_id, reason, owner) do
    Phoenix.PubSub.broadcast(
      ClaudetteRelay.PubSub,
      member_topic(team_id, account_id),
      :team_membership_ended
    )

    payload = %{team_id: team_id, account_id: account_id, reason: reason, owner_account_id: owner}
    devices = member_device_ids(team_id) ++ Devices.active_device_ids(account_id)
    Enum.each(Enum.uniq(devices), &Notify.device(&1, "team_member_left", payload))
  end

  defp share_device(ctx, team_id, shared) do
    with {:ok, team_id} <- cast_id(team_id),
         :ok <- check(member?(team_id, ctx.account_id), :unauthorized),
         :ok <- set_shared(team_id, ctx, shared) do
      Phoenix.PubSub.broadcast(
        ClaudetteRelay.PubSub,
        share_topic(team_id, ctx.device_id),
        :team_share_changed
      )

      {:ok, %{}}
    end
  end

  # The insert needs the membership row (composite foreign key), so a share
  # racing a removal either lands first and is cascaded away, or fails here.
  defp set_shared(team_id, ctx, true) do
    %TeamSharedDevice{
      team_id: team_id,
      device_id: ctx.device_id,
      account_id: ctx.account_id,
      inserted_at: DateTime.utc_now()
    }
    |> Ecto.Changeset.change()
    |> Ecto.Changeset.foreign_key_constraint(:team_id, name: :team_shared_devices_team_id_fkey)
    |> Repo.insert(on_conflict: :nothing)
    |> case do
      {:ok, _} -> :ok
      {:error, _} -> {:error, :unauthorized}
    end
  end

  defp set_shared(team_id, ctx, false) do
    Repo.delete_all(
      from s in TeamSharedDevice, where: s.team_id == ^team_id and s.device_id == ^ctx.device_id
    )

    :ok
  end

  ## team_list

  defp list(ctx) do
    teams =
      Repo.all(
        from t in Team,
          join: m in TeamMember,
          on: m.team_id == t.id and m.account_id == ^ctx.account_id,
          order_by: [asc: m.joined_at, asc: t.id]
      )

    team_ids = Enum.map(teams, & &1.id)

    members =
      Repo.all(
        from m in TeamMember,
          join: a in Account,
          on: a.id == m.account_id,
          where: m.team_id in ^team_ids,
          order_by: [asc: m.joined_at, asc: m.account_id],
          select: {m.team_id, m.account_id, a.display_name}
      )

    heads = heads(members |> Enum.map(&elem(&1, 1)) |> Enum.uniq())

    shared =
      Repo.all(
        from s in TeamSharedDevice,
          join: d in subquery(active_devices()),
          on: d.device_id == s.device_id and d.account_id == s.account_id,
          where: s.team_id in ^team_ids,
          order_by: [asc: s.inserted_at, asc: s.device_id],
          select: {s.team_id, s.account_id, s.device_id}
      )

    members = Enum.group_by(members, &elem(&1, 0))
    shared = Enum.group_by(shared, &elem(&1, 0))

    {:ok,
     %{
       teams:
         Enum.map(teams, fn t ->
           %{
             team_id: t.id,
             name: t.name,
             owner_account_id: t.owner_account_id,
             members:
               for {_, account_id, name} <- Map.get(members, t.id, []) do
                 %{account_id: account_id, display_name: name, head: Map.get(heads, account_id)}
               end,
             shared_devices:
               for {_, account_id, device_id} <- Map.get(shared, t.id, []) do
                 %{account_id: account_id, device_id: Encoding.b64(device_id)}
               end
           }
         end),
       invites: pending_invites(ctx.account_id)
     }}
  end

  # Targeted invites waiting for this account. A device that was offline when
  # `team_invited` was pushed learns of them here (pushes are not replayed, 7.3).
  # Void ones are left out, as in the caps, so the per-target cap also bounds
  # this list.
  defp pending_invites(account_id) do
    Repo.all(
      from [i, _d] in open_invites_query(),
        join: t in Team,
        on: t.id == i.team_id,
        join: a in Account,
        on: a.id == i.inviter_account_id,
        where: i.target_account_id == ^account_id,
        order_by: [asc: i.inserted_at, asc: i.id],
        select: {i, t.name, a.display_name}
    )
    |> Enum.map(fn {i, name, inviter_name} -> invited_payload(i, name, inviter_name) end)
  end

  defp invited_payload(invite, team_name, inviter_name) do
    %{
      invite_id: invite.id,
      team_id: invite.team_id,
      name: team_name,
      inviter: %{account_id: invite.inviter_account_id, display_name: inviter_name}
    }
  end

  ## Invites (12.3)

  defp create_invite(
         ctx,
         %{"team_id" => team_id, "invite" => invite_b64, "signature" => sig_b64} =
           payload
       ) do
    now_ms = System.system_time(:millisecond)
    max_ms = (Config.timeout(:team_invite_max_ttl_s) + Config.timeout(:clock_skew_s)) * 1000

    with {:ok, team_id} <- cast_id(team_id, :invalid_request),
         {:ok, target} <- target(Map.get(payload, "target_account_id")),
         {:ok, record} <- Encoding.decode_b64(invite_b64) |> ok_or(:invalid_request),
         {:ok, sig} <- Encoding.decode_b64(sig_b64, 64) |> ok_or(:invalid_request),
         {:ok, inv} <- Layouts.parse_team_invite(record) |> ok_or(:invalid_request),
         :ok <- check(inv.origin == Config.origin(), :invalid_request),
         :ok <- check(inv.team_id == bin(team_id), :invalid_request),
         :ok <- check(inv.inviter_account_id == ctx.account_bin, :invalid_request),
         :ok <- check(inv.inviter_device_id == ctx.device_id, :invalid_request),
         :ok <- check(inv.target_account_id == (target && bin(target)), :invalid_request),
         :ok <-
           check(inv.expires_at > now_ms and inv.expires_at <= now_ms + max_ms, :invalid_request),
         :ok <- check(Keys.verify(record, sig, ctx.device_id), :signature_invalid),
         {:ok, {invite, team}} <- insert_invite(ctx, team_id, target, inv, record, sig) do
      if target do
        inviter = Accounts.get(ctx.account_id)
        payload = invited_payload(invite, team.name, inviter.display_name)
        Enum.each(Devices.active_device_ids(target), &Notify.device(&1, "team_invited", payload))
      end

      {:ok, %{invite_id: invite.id}}
    end
  end

  defp create_invite(_ctx, _payload), do: {:error, :invalid_request}

  defp target(nil), do: {:ok, nil}
  defp target(id), do: cast_id(id, :invalid_request)

  defp insert_invite(ctx, team_id, target, inv, record, sig) do
    Repo.transaction(fn ->
      team = lock_team(team_id)

      cond do
        is_nil(team) or not member?(team_id, ctx.account_id) ->
          Repo.rollback(:unauthorized)

        target && is_nil(Accounts.get(target)) ->
          Repo.rollback(:invalid_request)

        target && member?(team_id, target) ->
          Repo.rollback(:already_member)

        open_invites(team_id) >= Config.policy(:open_invites_per_team) ->
          Repo.rollback({:too_many_invites, :team})

        # One open invite per (team, target), and a cap across teams, so a
        # target cannot be flooded and stray invites cannot pile up.
        target && open_targeted(target, team_id) > 0 ->
          Repo.rollback({:too_many_invites, :team_target})

        target && open_targeted(target) >= Config.policy(:open_invites_per_target) ->
          Repo.rollback({:too_many_invites, :target})

        true ->
          %TeamInvite{
            id: Encoding.bin_to_uuid(inv.invite_id),
            team_id: team_id,
            inviter_account_id: ctx.account_id,
            inviter_device_id: ctx.device_id,
            target_account_id: target,
            secret_hash: inv.secret_hash,
            record: record,
            signature: sig,
            expires_at: DateTime.from_unix!(inv.expires_at * 1000, :microsecond),
            inserted_at: DateTime.utc_now()
          }
          |> Ecto.Changeset.change()
          # invite_id is the inviter's; one that is already stored is refused.
          |> Ecto.Changeset.unique_constraint(:id, name: :team_invites_pkey)
          |> Repo.insert()
          |> case do
            {:ok, invite} -> {invite, team}
            {:error, _} -> Repo.rollback(:invalid_request)
          end
      end
    end)
  end

  defp redeem_invite(ctx, %{"invite_id" => invite_id} = payload) do
    with {:ok, invite_id} <- cast_id(invite_id, :invalid_invite),
         {:ok, secret} <- secret(Map.get(payload, "secret")),
         {:ok, {invite, team}} <- claim_invite(ctx, invite_id, secret) do
      inviter = Accounts.get(invite.inviter_account_id)
      me = Accounts.get(ctx.account_id)

      notify_members(team.id, "team_member_joined", %{
        team_id: team.id,
        account_id: ctx.account_id,
        display_name: me.display_name,
        head: Devices.head(ctx.account_id)
      })

      {:ok,
       %{
         team_id: team.id,
         name: team.name,
         invite: %{record: Encoding.b64(invite.record), signature: Encoding.b64(invite.signature)},
         inviter: %{account_id: inviter.id, display_name: inviter.display_name}
       }}
    end
  end

  defp redeem_invite(_ctx, _payload), do: {:error, :invalid_request}

  defp secret(nil), do: {:ok, nil}
  defp secret(value), do: Encoding.decode_b64(value, 32) |> ok_or(:invalid_invite)

  # Exactly once: the conditional UPDATE below is the only way an invite
  # becomes used, and the membership is inserted in the same transaction.
  # The team lock serialises it with removals (which cascade the inviter's
  # invites away) and with the member cap.
  defp claim_invite(ctx, invite_id, secret) do
    Repo.transaction(fn ->
      invite = Repo.get(TeamInvite, invite_id) || Repo.rollback(:invalid_invite)
      :ok = authorized_redeem(invite, ctx.account_id, secret) |> or_rollback()
      # Account, then team (see the moduledoc). The account lock makes
      # teams_per_account exact across concurrent creates and redeems.
      lock_account(ctx.account_id)
      team = lock_team(invite.team_id) || Repo.rollback(:invalid_invite)
      now = DateTime.utc_now()
      invite = Repo.get(TeamInvite, invite_id) || Repo.rollback(:invalid_invite)

      # The invite's own state first, then the joiner's and the team's.
      cond do
        invite.used_at || invite.declined_at ->
          Repo.rollback(:invalid_invite)

        DateTime.compare(invite.expires_at, now) != :gt ->
          Repo.rollback(:invite_expired)

        not inviter_active?(lock_inviter(invite)) ->
          Repo.rollback(:invalid_invite)

        member?(team.id, ctx.account_id) ->
          Repo.rollback(:already_member)

        member_count(team.id) >= Config.policy(:members_per_team) ->
          Repo.rollback(:team_full)

        team_count(ctx.account_id) >= Config.policy(:teams_per_account) ->
          Repo.rollback(:too_many_teams)

        true ->
          query =
            from i in TeamInvite,
              where:
                i.id == ^invite_id and is_nil(i.used_at) and is_nil(i.declined_at) and
                  i.expires_at > ^now,
              select: i

          case Repo.update_all(query, set: [used_at: now, used_by_account_id: ctx.account_id]) do
            {1, [invite]} ->
              Repo.insert!(%TeamMember{
                team_id: team.id,
                account_id: ctx.account_id,
                joined_at: now
              })

              # Other invites addressed to the new member are moot now.
              Repo.delete_all(
                from i in TeamInvite,
                  where:
                    i.team_id == ^team.id and i.target_account_id == ^ctx.account_id and
                      is_nil(i.used_at) and i.expires_at > ^now
              )

              {invite, team}

            # A decline committed in between (decline takes no team lock).
            {0, _} ->
              Repo.rollback(:invalid_invite)
          end
      end
    end)
  end

  # KEY SHARE on the inviter's account waits for a revoke append or a
  # recovery in flight (both hold it FOR UPDATE), so `inviter_active?` sees
  # their result. It conflicts with nothing else: crossed redeems (each the
  # other's inviter) hold NO KEY UPDATE on their own account and KEY SHARE on
  # the other's, which are compatible.
  defp lock_inviter(invite) do
    Repo.one(
      from a in Account,
        where: a.id == ^invite.inviter_account_id,
        select: a.id,
        lock: "FOR KEY SHARE"
    )

    invite
  end

  # The device that signed the invite is still active in the inviter's
  # current log epoch: a revoked device or a recovered account (5.2) voids it.
  defp inviter_active?(invite) do
    match?(
      %{account_id: account} when account == invite.inviter_account_id,
      Devices.active_device(invite.inviter_device_id)
    )
  end

  # Before anything about the invite's state is revealed: the caller is its
  # target, or holds the link secret.
  defp authorized_redeem(%TeamInvite{target_account_id: nil, secret_hash: hash}, _account, secret)
       when is_binary(secret) do
    if Keys.sha256(secret) == hash, do: :ok, else: {:error, :invalid_invite}
  end

  defp authorized_redeem(%TeamInvite{target_account_id: account}, account, nil), do: :ok
  defp authorized_redeem(_invite, _account, _secret), do: {:error, :invalid_invite}

  defp decline_invite(ctx, invite_id) do
    with {:ok, invite_id} <- cast_id(invite_id, :invalid_invite) do
      now = DateTime.utc_now()

      query =
        from i in TeamInvite,
          where:
            i.id == ^invite_id and i.target_account_id == ^ctx.account_id and is_nil(i.used_at) and
              is_nil(i.declined_at) and i.expires_at > ^now

      case Repo.update_all(query, set: [declined_at: now]) do
        {1, _} -> {:ok, %{}}
        {0, _} -> {:error, :invalid_invite}
      end
    end
  end

  ## Helpers

  defp lock_account(account_id) do
    Repo.one(
      from a in Account, where: a.id == ^account_id, select: a.id, lock: "FOR NO KEY UPDATE"
    ) || Repo.rollback(:invalid_request)
  end

  defp lock_team(team_id),
    do: Repo.one(from t in Team, where: t.id == ^team_id, lock: "FOR UPDATE")

  defp team_count(account_id),
    do: Repo.aggregate(from(m in TeamMember, where: m.account_id == ^account_id), :count)

  defp member_count(team_id),
    do: Repo.aggregate(from(m in TeamMember, where: m.team_id == ^team_id), :count)

  defp open_invites(team_id),
    do: Repo.aggregate(from(i in open_invites_query(), where: i.team_id == ^team_id), :count)

  defp open_targeted(target, team_id \\ nil) do
    query = from i in open_invites_query(), where: i.target_account_id == ^target
    query = if team_id, do: where(query, [i], i.team_id == ^team_id), else: query
    Repo.aggregate(query, :count)
  end

  # Invites that can still be redeemed. A void one (its inviter device is no
  # longer active, see `inviter_active?/1`) keeps its row until the sweeper
  # takes it, but holds no slot of the caps and is not listed. Voiding is
  # permanent, so a slot freed here is never claimed back.
  defp open_invites_query do
    now = DateTime.utc_now()

    from i in TeamInvite,
      join: d in subquery(active_devices()),
      on: d.device_id == i.inviter_device_id and d.account_id == i.inviter_account_id,
      where: is_nil(i.used_at) and is_nil(i.declined_at) and i.expires_at > ^now
  end

  # Active devices of each account's current log epoch.
  defp active_devices do
    from d in Device,
      join: a in Account,
      on: a.id == d.account_id and a.log_epoch == d.epoch,
      where: is_nil(d.revoked_seq) and is_nil(d.revoked_at)
  end

  defp member_device_ids(team_id) do
    Repo.all(
      from d in active_devices(),
        join: m in TeamMember,
        on: m.account_id == d.account_id,
        where: m.team_id == ^team_id,
        select: d.device_id
    )
  end

  defp notify_members(team_id, event, payload),
    do: Enum.each(member_device_ids(team_id), &Notify.device(&1, event, payload))

  # The head of each account's current log, in one query.
  defp heads([]), do: %{}

  defp heads(account_ids) do
    Repo.all(
      from e in LogEntry,
        join: a in Account,
        on: a.id == e.account_id and a.log_epoch == e.epoch,
        where: e.account_id in ^account_ids,
        distinct: e.account_id,
        order_by: [asc: e.account_id, desc: e.seq],
        select: {e.account_id, e.seq, e.entry_hash}
    )
    |> Map.new(fn {account_id, seq, hash} ->
      {account_id, %{seq: seq, hash: Encoding.b64(hash)}}
    end)
  end

  defp valid_name?(name), do: is_binary(name) and byte_size(name) in 1..64 and String.valid?(name)

  # An unknown or malformed team id is `unauthorized`, like a team the caller
  # is not in, so ids cannot be probed.
  defp cast_id(id, code \\ :unauthorized) do
    case Encoding.uuid_to_bin(id) do
      {:ok, _} -> {:ok, id}
      :error -> {:error, code}
    end
  end

  defp bin(uuid), do: uuid |> Encoding.uuid_to_bin() |> elem(1)

  defp check(true, _code), do: :ok
  defp check(_, code), do: {:error, code}

  defp ok_or({:ok, _} = ok, _code), do: ok
  defp ok_or(:error, code), do: {:error, code}

  defp or_rollback(:ok), do: :ok
  defp or_rollback({:error, code}), do: Repo.rollback(code)
end
