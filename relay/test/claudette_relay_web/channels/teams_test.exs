defmodule ClaudetteRelayWeb.TeamsTest do
  @moduledoc """
  Teams, team presence, sharing and invites over Channels (PROTOCOL.md 6.6,
  8.2, 12). Who sees whom: one test per invariant.
  """
  use ClaudetteRelay.RelayCase

  import ClaudetteRelay.ChannelHelpers
  import Ecto.Query, only: [from: 2]

  alias ClaudetteRelay.{Repo, Sweeper}
  alias ClaudetteRelay.Schemas.{TeamInvite, TeamMember}
  alias Phoenix.Socket.Broadcast

  @origin "https://relay.example.com"
  # Replies cross a channel process and the database; the default 100 ms is
  # tight on a loaded machine.
  @timeout 2_000

  setup do
    features_on()

    for {key, dev_name, name} <- [
          {:sean, "Sean's Mac", "Sean"},
          {:kim, "Kim's Mac", "Kim"},
          {:eve, "Eve's Mac", "Eve"}
        ],
        into: %{} do
      account = Fixtures.account_with_root(TestDevice.new(dev_name), name)
      {key, Map.put(account, :ch, join_device(account.root, account.tokens))}
    end
  end

  ## Helpers

  defp ok!(who, event, payload) do
    ref = push(who.ch, event, payload)
    assert_reply ref, :ok, response, @timeout
    response
  end

  defp error!(who, event, payload) do
    ref = push(who.ch, event, payload)
    assert_reply ref, :error, %{code: code}, @timeout
    code
  end

  # `too_many_invites` covers three caps; its message says which (16).
  defp too_many_invites!(who, payload) do
    ref = push(who.ch, "team_invite_create", payload)
    assert_reply ref, :error, %{code: "too_many_invites"} = error, @timeout
    assert Map.keys(error) == [:code, :message]
    error.message
  end

  defp create_team(who, name \\ "Platform"),
    do: ok!(who, "team_create", %{"name" => name}).team_id

  defp teams(who), do: ok!(who, "team_list", %{})

  defp link_invite(who, team_id, opts \\ []) do
    {id, secret, record, sig} =
      TestDevice.team_invite(who.root, bin(team_id), who.account_bin, opts)

    response =
      ok!(who, "team_invite_create", %{
        "team_id" => team_id,
        "invite" => record,
        "signature" => sig
      })

    assert response.invite_id == Encoding.bin_to_uuid(id)
    {response.invite_id, Encoding.b64(secret)}
  end

  defp targeted_invite(who, team_id, target) do
    {id, nil, record, sig} =
      TestDevice.team_invite(who.root, bin(team_id), who.account_bin, target: target.account_bin)

    ok!(who, "team_invite_create", %{
      "team_id" => team_id,
      "target_account_id" => target.account_id,
      "invite" => record,
      "signature" => sig
    })

    Encoding.bin_to_uuid(id)
  end

  defp redeem(who, invite_id, secret),
    do: push(who.ch, "team_invite_redeem", %{"invite_id" => invite_id, "secret" => secret})

  # `who` joins the team through a link invite from `inviter`.
  defp add_member(inviter, who, team_id) do
    {invite_id, secret} = link_invite(inviter, team_id)
    ref = redeem(who, invite_id, secret)
    assert_reply ref, :ok, %{team_id: ^team_id}, @timeout
  end

  defp share(who, team_id, shared \\ true),
    do: ok!(who, "team_share_device", %{"team_id" => team_id, "shared" => shared})

  defp connectable(who), do: ok!(who, "presence_update", %{"connectable" => true})

  defp connect_request(guest, host) do
    {_id, request, sig} =
      TestDevice.connect_request(guest.root, host.root, @origin, guest.account_bin)

    push(guest.ch, "connect_request", %{
      "to_device_id" => host.root.device_id,
      "request" => request,
      "signature" => sig
    })
  end

  defp log_get(reader, owner),
    do: push(reader.ch, "device_log_get", %{"account_id" => owner.account_id})

  defp member_ids(team), do: Enum.map(team.members, & &1.account_id)

  ## Teams

  describe "teams" do
    test "the creator is the owner and only member; other accounts do not see the team", ctx do
      team_id = create_team(ctx.sean)

      assert %{teams: [team], invites: []} = teams(ctx.sean)
      assert team.team_id == team_id
      assert team.name == "Platform"
      assert team.owner_account_id == ctx.sean.account_id
      assert [%{display_name: "Sean", head: %{seq: 0}}] = team.members
      assert team.shared_devices == []

      assert %{teams: []} = teams(ctx.kim)
    end

    test "a name must be 1 to 64 bytes", ctx do
      assert error!(ctx.sean, "team_create", %{"name" => ""}) == "invalid_request"

      assert error!(ctx.sean, "team_create", %{"name" => String.duplicate("x", 65)}) ==
               "invalid_request"
    end

    test "an account may be in at most teams_per_account teams", ctx do
      put_keyword(:policy, teams_per_account: 1)
      create_team(ctx.sean)
      assert error!(ctx.sean, "team_create", %{"name" => "Second"}) == "too_many_teams"
    end

    test "only the owner renames the team or removes members", ctx do
      team_id = create_team(ctx.sean)
      add_member(ctx.sean, ctx.kim, team_id)
      add_member(ctx.sean, ctx.eve, team_id)

      rename = %{"team_id" => team_id, "name" => "Infra"}
      assert error!(ctx.kim, "team_rename", rename) == "unauthorized"

      remove = %{"team_id" => team_id, "account_id" => ctx.eve.account_id}
      assert error!(ctx.kim, "team_remove_member", remove) == "unauthorized"
      assert ctx.eve.account_id in member_ids(hd(teams(ctx.sean).teams))

      @endpoint.subscribe("device:" <> ctx.kim.root.device_id)
      ok!(ctx.sean, "team_rename", rename)

      assert_receive %Broadcast{event: "team_renamed", payload: %{name: "Infra"}}, @timeout
      assert [%{name: "Infra"}] = teams(ctx.kim).teams
    end

    test "an owner who leaves hands the team to the longest-standing member; the last one to leave deletes it",
         ctx do
      team_id = create_team(ctx.sean)
      add_member(ctx.sean, ctx.kim, team_id)
      add_member(ctx.sean, ctx.eve, team_id)

      @endpoint.subscribe("device:" <> ctx.kim.root.device_id)
      kim_id = ctx.kim.account_id
      ok!(ctx.sean, "team_leave", %{"team_id" => team_id})
      assert [%{owner_account_id: ^kim_id}] = teams(ctx.kim).teams

      # The hand-over reaches the new owner with the leave.
      assert_receive %Broadcast{
                       event: "team_member_left",
                       payload: %{reason: "left", owner_account_id: ^kim_id}
                     },
                     @timeout

      ok!(ctx.eve, "team_leave", %{"team_id" => team_id})
      ok!(ctx.kim, "team_leave", %{"team_id" => team_id})
      refute Repo.get(ClaudetteRelay.Schemas.Team, team_id)

      assert_receive %Broadcast{
                       event: "team_member_left",
                       payload: %{account_id: ^kim_id, owner_account_id: nil}
                     },
                     @timeout
    end

    test "a non-member cannot act on a team", ctx do
      team_id = create_team(ctx.sean)

      for {event, payload} <- [
            {"team_leave", %{"team_id" => team_id}},
            {"team_share_device", %{"team_id" => team_id, "shared" => true}},
            {"team_rename", %{"team_id" => team_id, "name" => "Mine"}},
            {"team_remove_member", %{"team_id" => team_id, "account_id" => ctx.sean.account_id}}
          ] do
        assert error!(ctx.kim, event, payload) == "unauthorized", event
      end
    end
  end

  ## Who sees whom

  describe "the team topic" do
    test "only a member account may join team:<id>", ctx do
      team_id = create_team(ctx.sean)

      assert {:error, %{code: "unauthorized_topic"}} =
               join_team(ctx.kim.root, ctx.kim.tokens, team_id)

      assert {:error, %{code: "unauthorized_topic"}} =
               join_team(ctx.kim.root, ctx.kim.tokens, "not-a-uuid")

      assert {:ok, _, _} = join_team(ctx.sean.root, ctx.sean.tokens, team_id)
    end

    test "only shared devices are tracked, with the 7.5 meta plus account_id", ctx do
      team_id = create_team(ctx.sean)
      add_member(ctx.sean, ctx.kim, team_id)
      share(ctx.sean, team_id)

      {:ok, _, _} =
        join_team(ctx.sean.root, ctx.sean.tokens, team_id, %{"app_version" => "0.31.0"})

      assert_push "presence_state", _, @timeout
      {:ok, _, _} = join_team(ctx.kim.root, ctx.kim.tokens, team_id)
      assert_push "presence_state", state, @timeout

      sean_key = ctx.sean.root.device_id
      assert [sean_key] == Map.keys(state)
      %{metas: [meta]} = state[sean_key]

      assert meta |> Map.delete(:phx_ref) |> Map.keys() |> Enum.sort() ==
               [:account_id, :app_version, :connectable, :device_id, :online_at]

      assert meta.account_id == ctx.sean.account_id
      assert meta.app_version == "0.31.0"
    end

    test "unsharing drops the device's team presence", ctx do
      team_id = create_team(ctx.sean)
      share(ctx.sean, team_id)
      {:ok, _, _} = join_team(ctx.sean.root, ctx.sean.tokens, team_id)
      assert_push "presence_state", _, @timeout
      key = ctx.sean.root.device_id
      assert_broadcast "presence_diff", %{joins: %{^key => _}}, @timeout

      share(ctx.sean, team_id, false)
      assert_broadcast "presence_diff", %{leaves: %{^key => _}}, @timeout
      assert %{teams: [%{shared_devices: []}]} = teams(ctx.sean)
    end

    test "presence is per team: a device shared with one team is absent from another (B8)",
         ctx do
      shared_team = create_team(ctx.sean, "Shared")
      other_team = create_team(ctx.sean, "Other")
      share(ctx.sean, shared_team)

      {:ok, _, _} = join_team(ctx.sean.root, ctx.sean.tokens, other_team)
      assert_push "presence_state", state, @timeout
      assert state == %{}
    end

    test "connectable follows the device's presence_update", ctx do
      team_id = create_team(ctx.sean)
      share(ctx.sean, team_id)
      {:ok, _, _} = join_team(ctx.sean.root, ctx.sean.tokens, team_id)
      key = ctx.sean.root.device_id

      assert_broadcast "presence_diff",
                       %{joins: %{^key => %{metas: [%{connectable: false}]}}},
                       @timeout

      connectable(ctx.sean)

      assert_broadcast "presence_diff",
                       %{joins: %{^key => %{metas: [%{connectable: true}]}}},
                       @timeout
    end
  end

  describe "team_list" do
    test "shows members with heads and only shared, active devices", ctx do
      team_id = create_team(ctx.sean)
      add_member(ctx.sean, ctx.kim, team_id)
      phone = TestDevice.new("Sean's Phone", 2)
      phone_tokens = Fixtures.enrol(ctx.sean.account_id, ctx.sean.root, phone)
      phone_ch = join_device(phone, phone_tokens)
      share(ctx.sean, team_id)
      ok!(%{ch: phone_ch}, "team_share_device", %{"team_id" => team_id, "shared" => true})

      [team] = teams(ctx.kim).teams
      assert Enum.sort(member_ids(team)) == Enum.sort([ctx.sean.account_id, ctx.kim.account_id])
      assert Enum.find(team.members, &(&1.account_id == ctx.sean.account_id)).head.seq == 1

      assert Enum.sort(Enum.map(team.shared_devices, & &1.device_id)) ==
               Enum.sort([ctx.sean.root.device_id, phone.device_id])

      # The phone is revoked: it is no longer listed, though its row remains.
      entry = revoke_entry(ctx.sean.account_id, ctx.sean.root, phone)
      ok!(ctx.sean, "device_log_append", %{"entry" => entry})

      [team] = teams(ctx.kim).teams
      assert [%{device_id: id}] = team.shared_devices
      assert id == ctx.sean.root.device_id
    end
  end

  describe "reachability (8.2)" do
    test "a member reaches a device shared with the team, and nothing else", ctx do
      team_id = create_team(ctx.sean)
      connectable(ctx.sean)

      assert_reply connect_request(ctx.kim, ctx.sean), :error, %{code: "not_reachable"}, @timeout

      add_member(ctx.sean, ctx.kim, team_id)
      assert_reply connect_request(ctx.kim, ctx.sean), :error, %{code: "not_reachable"}, @timeout

      share(ctx.sean, team_id)
      assert_reply connect_request(ctx.kim, ctx.sean), :ok, %{request_id: _}, @timeout

      # A non-member is still refused.
      assert_reply connect_request(ctx.eve, ctx.sean), :error, %{code: "not_reachable"}, @timeout
    end
  end

  describe "device_log_get across accounts (6.6)" do
    test "members of a common team may read each other's logs", ctx do
      team_id = create_team(ctx.sean)
      assert_reply log_get(ctx.kim, ctx.sean), :error, %{code: "unauthorized"}, @timeout

      add_member(ctx.sean, ctx.kim, team_id)
      assert_reply log_get(ctx.kim, ctx.sean), :ok, %{entries: [_]}, @timeout
      assert_reply log_get(ctx.sean, ctx.kim), :ok, %{entries: [_]}, @timeout
      assert_reply log_get(ctx.eve, ctx.sean), :error, %{code: "unauthorized"}, @timeout
    end
  end

  ## Invites

  describe "link invites" do
    test "redeeming joins the team and returns the signed record; members hear of it", ctx do
      team_id = create_team(ctx.sean)
      {invite_id, secret} = link_invite(ctx.sean, team_id)
      @endpoint.subscribe("device:" <> ctx.sean.root.device_id)

      ref = redeem(ctx.kim, invite_id, secret)
      assert_reply ref, :ok, response, @timeout
      assert response.team_id == team_id
      assert response.name == "Platform"
      assert response.inviter == %{account_id: ctx.sean.account_id, display_name: "Sean"}

      {:ok, record} = Encoding.decode_b64(response.invite.record)
      {:ok, parsed} = Layouts.parse_team_invite(record)
      assert parsed.team_id == bin(team_id)

      kim_id = ctx.kim.account_id

      assert_receive %Broadcast{
                       event: "team_member_joined",
                       payload: %{account_id: ^kim_id, display_name: "Kim", head: %{seq: 0}}
                     },
                     @timeout
    end

    test "an invite is single use", ctx do
      team_id = create_team(ctx.sean)
      {invite_id, secret} = link_invite(ctx.sean, team_id)
      assert_reply redeem(ctx.kim, invite_id, secret), :ok, _, @timeout
      assert_reply redeem(ctx.eve, invite_id, secret), :error, %{code: "invalid_invite"}, @timeout
      refute ctx.eve.account_id in member_ids(hd(teams(ctx.sean).teams))
    end

    test "an expired invite is refused with invite_expired", ctx do
      team_id = create_team(ctx.sean)
      {invite_id, secret} = link_invite(ctx.sean, team_id)

      Repo.update_all(
        from(i in TeamInvite, where: i.id == ^invite_id),
        set: [expires_at: DateTime.add(DateTime.utc_now(), -1, :second)]
      )

      assert_reply redeem(ctx.kim, invite_id, secret), :error, %{code: "invite_expired"}, @timeout
    end

    test "an invite may expire at most 7 days ahead", ctx do
      team_id = create_team(ctx.sean)
      too_late = System.system_time(:millisecond) + 8 * 86_400_000

      {_, _, record, sig} =
        TestDevice.team_invite(ctx.sean.root, bin(team_id), ctx.sean.account_bin,
          expires_at: too_late
        )

      payload = %{"team_id" => team_id, "invite" => record, "signature" => sig}
      assert error!(ctx.sean, "team_invite_create", payload) == "invalid_request"
    end

    test "an invite dies with its inviter device: revoked", ctx do
      team_id = create_team(ctx.sean)
      phone = TestDevice.new("Sean's Phone", 2)
      phone_tokens = Fixtures.enrol(ctx.sean.account_id, ctx.sean.root, phone)
      phone_who = %{ctx.sean | root: phone, ch: join_device(phone, phone_tokens)}
      {invite_id, secret} = link_invite(phone_who, team_id)

      entry = revoke_entry(ctx.sean.account_id, ctx.sean.root, phone)
      ok!(ctx.sean, "device_log_append", %{"entry" => entry})

      assert_reply redeem(ctx.kim, invite_id, secret), :error, %{code: "invalid_invite"}, @timeout
    end

    test "an invite dies with its inviter device: account recovered", ctx do
      team_id = create_team(ctx.sean)
      {invite_id, secret} = link_invite(ctx.sean, team_id)
      {:ok, _} = ClaudetteRelay.Accounts.recover(ctx.sean.account_id)

      assert_reply redeem(ctx.kim, invite_id, secret), :error, %{code: "invalid_invite"}, @timeout
    end

    test "a used invite is refused as used before membership is checked", ctx do
      team_id = create_team(ctx.sean)
      {invite_id, secret} = link_invite(ctx.sean, team_id)
      assert_reply redeem(ctx.kim, invite_id, secret), :ok, _, @timeout
      assert_reply redeem(ctx.kim, invite_id, secret), :error, %{code: "invalid_invite"}, @timeout
    end

    test "a wrong secret is refused and leaves the invite usable", ctx do
      team_id = create_team(ctx.sean)
      {invite_id, secret} = link_invite(ctx.sean, team_id)
      wrong = Encoding.b64(:crypto.strong_rand_bytes(32))

      assert_reply redeem(ctx.eve, invite_id, wrong), :error, %{code: "invalid_invite"}, @timeout
      assert_reply redeem(ctx.eve, invite_id, nil), :error, %{code: "invalid_invite"}, @timeout
      assert_reply redeem(ctx.kim, invite_id, secret), :ok, _, @timeout
    end

    test "a forged inviter signature is refused", ctx do
      team_id = create_team(ctx.sean)

      # Signed by a key other than the sending device's.
      {_, _, record, sig} =
        TestDevice.team_invite(ctx.sean.root, bin(team_id), ctx.sean.account_bin,
          signer: ctx.eve.root
        )

      payload = %{"team_id" => team_id, "invite" => record, "signature" => sig}
      assert error!(ctx.sean, "team_invite_create", payload) == "signature_invalid"

      # A record naming another inviter device, validly signed by that device.
      {_, _, record, sig} =
        TestDevice.team_invite(ctx.eve.root, bin(team_id), ctx.sean.account_bin)

      payload = %{"team_id" => team_id, "invite" => record, "signature" => sig}
      assert error!(ctx.sean, "team_invite_create", payload) == "invalid_request"
      assert Repo.aggregate(TeamInvite, :count) == 0
    end

    test "only a member may invite, and an invite_id is used once", ctx do
      team_id = create_team(ctx.sean)

      {_, _, record, sig} =
        TestDevice.team_invite(ctx.kim.root, bin(team_id), ctx.kim.account_bin)

      payload = %{"team_id" => team_id, "invite" => record, "signature" => sig}
      assert error!(ctx.kim, "team_invite_create", payload) == "unauthorized"

      id = Ecto.UUID.bingenerate()
      link_invite(ctx.sean, team_id, invite_id: id)

      {_, _, record, sig} =
        TestDevice.team_invite(ctx.sean.root, bin(team_id), ctx.sean.account_bin, invite_id: id)

      payload = %{"team_id" => team_id, "invite" => record, "signature" => sig}
      assert error!(ctx.sean, "team_invite_create", payload) == "invalid_request"
    end

    test "a team has at most open_invites_per_team open invites", ctx do
      put_keyword(:policy, open_invites_per_team: 1)
      team_id = create_team(ctx.sean)
      link_invite(ctx.sean, team_id)

      {_, _, record, sig} =
        TestDevice.team_invite(ctx.sean.root, bin(team_id), ctx.sean.account_bin)

      payload = %{"team_id" => team_id, "invite" => record, "signature" => sig}

      assert too_many_invites!(ctx.sean, payload) ==
               "Too many open invites for this team"
    end

    test "void invites hold no slot of the per-team cap: account recovered", ctx do
      put_keyword(:policy, open_invites_per_team: 1)
      team_id = create_team(ctx.sean)
      add_member(ctx.sean, ctx.kim, team_id)
      link_invite(ctx.sean, team_id)

      {_, _, record, sig} =
        TestDevice.team_invite(ctx.kim.root, bin(team_id), ctx.kim.account_bin)

      payload = %{"team_id" => team_id, "invite" => record, "signature" => sig}
      assert error!(ctx.kim, "team_invite_create", payload) == "too_many_invites"

      {:ok, _} = ClaudetteRelay.Accounts.recover(ctx.sean.account_id)
      ok!(ctx.kim, "team_invite_create", payload)
    end

    test "a full team refuses a redeem without using up the invite", ctx do
      put_keyword(:policy, members_per_team: 1)
      team_id = create_team(ctx.sean)
      {invite_id, secret} = link_invite(ctx.sean, team_id)
      assert_reply redeem(ctx.kim, invite_id, secret), :error, %{code: "team_full"}, @timeout
      assert is_nil(Repo.get(TeamInvite, invite_id).used_at)
    end
  end

  describe "targeted invites" do
    test "reach the target's devices, are listed for it, and only it may redeem", ctx do
      team_id = create_team(ctx.sean)
      @endpoint.subscribe("device:" <> ctx.kim.root.device_id)
      invite_id = targeted_invite(ctx.sean, team_id, ctx.kim)

      assert_receive %Broadcast{
                       event: "team_invited",
                       payload: %{invite_id: ^invite_id, team_id: ^team_id, name: "Platform"}
                     },
                     @timeout

      assert [%{invite_id: ^invite_id}] = teams(ctx.kim).invites
      assert teams(ctx.eve).invites == []

      assert_reply redeem(ctx.eve, invite_id, nil), :error, %{code: "invalid_invite"}, @timeout
      assert_reply redeem(ctx.kim, invite_id, nil), :ok, %{team_id: ^team_id}, @timeout
      assert teams(ctx.kim).invites == []
    end

    test "one open invite per team and target, and a cap per target", ctx do
      team_id = create_team(ctx.sean)
      targeted_invite(ctx.sean, team_id, ctx.kim)

      {_, nil, record, sig} =
        TestDevice.team_invite(ctx.sean.root, bin(team_id), ctx.sean.account_bin,
          target: ctx.kim.account_bin
        )

      payload = %{
        "team_id" => team_id,
        "target_account_id" => ctx.kim.account_id,
        "invite" => record,
        "signature" => sig
      }

      assert too_many_invites!(ctx.sean, payload) ==
               "The invited account already has an open invite to this team"

      put_keyword(:policy, open_invites_per_target: 1)
      other_team = create_team(ctx.sean, "Other")

      {_, nil, record, sig} =
        TestDevice.team_invite(ctx.sean.root, bin(other_team), ctx.sean.account_bin,
          target: ctx.kim.account_bin
        )

      payload = %{payload | "team_id" => other_team, "invite" => record, "signature" => sig}

      assert too_many_invites!(ctx.sean, payload) ==
               "Too many open invites for the invited account"
    end

    test "void invites hold no slot of the per-target caps: inviter device revoked", ctx do
      team_id = create_team(ctx.sean)
      other_team = create_team(ctx.sean, "Other")
      phone = TestDevice.new("Sean's Phone", 2)
      phone_tokens = Fixtures.enrol(ctx.sean.account_id, ctx.sean.root, phone)
      phone_who = %{ctx.sean | root: phone, ch: join_device(phone, phone_tokens)}
      targeted_invite(phone_who, team_id, ctx.kim)

      entry = revoke_entry(ctx.sean.account_id, ctx.sean.root, phone)
      ok!(ctx.sean, "device_log_append", %{"entry" => entry})

      # The cap across teams, then one open invite per (team, target).
      put_keyword(:policy, open_invites_per_target: 1)
      targeted_invite(ctx.sean, other_team, ctx.kim)
      put_keyword(:policy, open_invites_per_target: 2)
      targeted_invite(ctx.sean, team_id, ctx.kim)

      # The live invites still count.
      {_, nil, record, sig} =
        TestDevice.team_invite(ctx.sean.root, bin(team_id), ctx.sean.account_bin,
          target: ctx.kim.account_bin
        )

      payload = %{
        "team_id" => team_id,
        "target_account_id" => ctx.kim.account_id,
        "invite" => record,
        "signature" => sig
      }

      assert error!(ctx.sean, "team_invite_create", payload) == "too_many_invites"
    end

    test "a void invite is not listed, a live one is, and a re-sent one shows once", ctx do
      team_id = create_team(ctx.sean)
      other_team = create_team(ctx.sean, "Other")
      phone = TestDevice.new("Sean's Phone", 2)
      phone_tokens = Fixtures.enrol(ctx.sean.account_id, ctx.sean.root, phone)
      phone_who = %{ctx.sean | root: phone, ch: join_device(phone, phone_tokens)}
      void = targeted_invite(phone_who, team_id, ctx.kim)
      live = targeted_invite(ctx.sean, other_team, ctx.kim)
      assert Enum.map(teams(ctx.kim).invites, & &1.invite_id) == [void, live]

      entry = revoke_entry(ctx.sean.account_id, ctx.sean.root, phone)
      ok!(ctx.sean, "device_log_append", %{"entry" => entry})
      assert Enum.map(teams(ctx.kim).invites, & &1.invite_id) == [live]

      resent = targeted_invite(ctx.sean, team_id, ctx.kim)

      assert [
               %{invite_id: ^live, team_id: ^other_team, name: "Other"},
               %{invite_id: ^resent, team_id: ^team_id, name: "Platform"}
             ] = teams(ctx.kim).invites
    end

    test "joining by any invite deletes the joiner's other invites to that team", ctx do
      team_id = create_team(ctx.sean)
      targeted = targeted_invite(ctx.sean, team_id, ctx.kim)
      add_member(ctx.sean, ctx.kim, team_id)

      assert teams(ctx.kim).invites == []
      refute Repo.get(TeamInvite, targeted)
    end

    test "a declined invite can no longer be redeemed", ctx do
      team_id = create_team(ctx.sean)
      invite_id = targeted_invite(ctx.sean, team_id, ctx.kim)

      assert error!(ctx.eve, "team_invite_decline", %{"invite_id" => invite_id}) ==
               "invalid_invite"

      ok!(ctx.kim, "team_invite_decline", %{"invite_id" => invite_id})
      assert_reply redeem(ctx.kim, invite_id, nil), :error, %{code: "invalid_invite"}, @timeout
    end

    test "an existing member cannot be invited", ctx do
      team_id = create_team(ctx.sean)
      add_member(ctx.sean, ctx.kim, team_id)

      {_, _, record, sig} =
        TestDevice.team_invite(ctx.sean.root, bin(team_id), ctx.sean.account_bin,
          target: ctx.kim.account_bin
        )

      payload = %{
        "team_id" => team_id,
        "target_account_id" => ctx.kim.account_id,
        "invite" => record,
        "signature" => sig
      }

      assert error!(ctx.sean, "team_invite_create", payload) == "already_member"
    end

    test "the payload's target must match the signed record", ctx do
      team_id = create_team(ctx.sean)

      {_, _, record, sig} =
        TestDevice.team_invite(ctx.sean.root, bin(team_id), ctx.sean.account_bin,
          target: ctx.kim.account_bin
        )

      payload = %{
        "team_id" => team_id,
        "target_account_id" => ctx.eve.account_id,
        "invite" => record,
        "signature" => sig
      }

      assert error!(ctx.sean, "team_invite_create", payload) == "invalid_request"
    end
  end

  ## Removal

  describe "removal" do
    setup ctx do
      team_id = create_team(ctx.sean)
      add_member(ctx.sean, ctx.kim, team_id)
      share(ctx.sean, team_id)
      share(ctx.kim, team_id)
      connectable(ctx.sean)
      connectable(ctx.kim)
      %{team_id: team_id}
    end

    test "ends the member's team presence and access at once", ctx do
      {:ok, _, kim_team} = join_team(ctx.kim.root, ctx.kim.tokens, ctx.team_id)
      kim_key = ctx.kim.root.device_id
      assert_broadcast "presence_diff", %{joins: %{^kim_key => _}}, @timeout

      # Before: Kim sees the team, reads Sean's log and reaches his device.
      # (A connect offer from Sean to Kim would give her 24 hours of access to
      # his log under 6.6, independent of the team, so none is made here.)
      assert [_] = teams(ctx.kim).teams
      assert_reply log_get(ctx.kim, ctx.sean), :ok, _, @timeout
      assert_reply connect_request(ctx.kim, ctx.sean), :ok, _, @timeout

      @endpoint.subscribe("device:" <> kim_key)
      Process.unlink(kim_team.channel_pid)
      monitor = Process.monitor(kim_team.channel_pid)

      ok!(ctx.sean, "team_remove_member", %{
        "team_id" => ctx.team_id,
        "account_id" => ctx.kim.account_id
      })

      # Her team channel closes (phx_close, not phx_error) and her device
      # leaves the team's presence.
      pid = kim_team.channel_pid
      assert_receive {:socket_close, ^pid, {:shutdown, :membership_ended}}, @timeout
      assert_receive {:DOWN, ^monitor, :process, ^pid, {:shutdown, :membership_ended}}, @timeout
      assert_broadcast "presence_diff", %{leaves: %{^kim_key => _}}, @timeout

      kim_id = ctx.kim.account_id

      assert_receive %Broadcast{
                       event: "team_member_left",
                       payload: %{account_id: ^kim_id, reason: "removed"}
                     },
                     @timeout

      # After: nothing.
      assert teams(ctx.kim).teams == []
      assert_reply log_get(ctx.kim, ctx.sean), :error, %{code: "unauthorized"}, @timeout
      assert_reply connect_request(ctx.kim, ctx.sean), :error, %{code: "not_reachable"}, @timeout
      assert_reply connect_request(ctx.sean, ctx.kim), :error, %{code: "not_reachable"}, @timeout

      assert {:error, %{code: "unauthorized_topic"}} =
               join_team(ctx.kim.root, ctx.kim.tokens, ctx.team_id)

      [team] = teams(ctx.sean).teams
      assert member_ids(team) == [ctx.sean.account_id]
      assert [%{device_id: sean_device}] = team.shared_devices
      assert sean_device == ctx.sean.root.device_id
    end

    test "leaving ends the leaver's team presence too", ctx do
      {:ok, _, kim_team} = join_team(ctx.kim.root, ctx.kim.tokens, ctx.team_id)
      Process.unlink(kim_team.channel_pid)
      monitor = Process.monitor(kim_team.channel_pid)

      ok!(ctx.kim, "team_leave", %{"team_id" => ctx.team_id})
      assert_receive {:DOWN, ^monitor, :process, _, {:shutdown, :membership_ended}}, @timeout
      assert teams(ctx.kim).teams == []
    end

    test "a former member's invites die with the membership", ctx do
      {invite_id, secret} = link_invite(ctx.kim, ctx.team_id)
      targeted = targeted_invite(ctx.kim, ctx.team_id, ctx.eve)

      ok!(ctx.sean, "team_remove_member", %{
        "team_id" => ctx.team_id,
        "account_id" => ctx.kim.account_id
      })

      # Not even Kim can use her own link to get back in.
      assert_reply redeem(ctx.kim, invite_id, secret), :error, %{code: "invalid_invite"}, @timeout
      assert_reply redeem(ctx.eve, invite_id, secret), :error, %{code: "invalid_invite"}, @timeout
      assert_reply redeem(ctx.eve, targeted, nil), :error, %{code: "invalid_invite"}, @timeout
      assert teams(ctx.eve).invites == []
    end

    test "a removed member cannot rejoin through another member's link", ctx do
      add_member(ctx.sean, ctx.eve, ctx.team_id)
      {invite_id, secret} = link_invite(ctx.eve, ctx.team_id)

      ok!(ctx.sean, "team_remove_member", %{
        "team_id" => ctx.team_id,
        "account_id" => ctx.kim.account_id
      })

      assert_reply redeem(ctx.kim, invite_id, secret), :error, %{code: "invalid_invite"}, @timeout
      refute ctx.kim.account_id in member_ids(hd(teams(ctx.sean).teams))
    end

    test "joining through an invite counts toward teams_per_account", ctx do
      put_keyword(:policy, teams_per_account: 1)
      create_team(ctx.eve, "Eve's own")
      {invite_id, secret} = link_invite(ctx.sean, ctx.team_id)

      assert_reply redeem(ctx.eve, invite_id, secret),
                   :error,
                   %{code: "too_many_teams"},
                   @timeout
    end

    test "the owner cannot remove itself; it leaves instead", ctx do
      payload = %{"team_id" => ctx.team_id, "account_id" => ctx.sean.account_id}
      assert error!(ctx.sean, "team_remove_member", payload) == "invalid_request"
    end
  end

  ## Feature switch

  describe "with teams switched off" do
    test "team events, the team topic, team reachability and team log access are off", ctx do
      team_id = create_team(ctx.sean)
      add_member(ctx.sean, ctx.kim, team_id)
      share(ctx.sean, team_id)
      connectable(ctx.sean)

      features = Application.fetch_env!(:claudette_relay, :features)
      put_env(:features, Map.put(features, :teams, false))

      assert error!(ctx.sean, "team_create", %{"name" => "X"}) == "feature_disabled"
      assert error!(ctx.sean, "team_list", %{}) == "feature_disabled"

      assert {:error, %{code: "feature_disabled"}} =
               join_team(ctx.sean.root, ctx.sean.tokens, team_id)

      assert_reply connect_request(ctx.kim, ctx.sean), :error, %{code: "not_reachable"}, @timeout
      assert_reply log_get(ctx.kim, ctx.sean), :error, %{code: "unauthorized"}, @timeout
      assert build_conn() |> get("/i/" <> Ecto.UUID.generate()) |> response(404)
    end
  end

  describe "the invite link page" do
    test "tells the user to open the link in Claudette and says nothing about the invite",
         ctx do
      team_id = create_team(ctx.sean, "Secret project")
      {invite_id, _} = link_invite(ctx.sean, team_id)

      body = build_conn() |> get("/i/" <> invite_id) |> html_response(200)
      assert body =~ "paste it into Claudette"
      refute body =~ "Secret project"
      assert body == build_conn() |> get("/i/" <> Ecto.UUID.generate()) |> html_response(200)
    end
  end

  describe "the sweeper" do
    test "keeps an expired invite for team_invite_grace_s, so a late redeem gets invite_expired",
         ctx do
      team_id = create_team(ctx.sean)
      {invite_id, secret} = link_invite(ctx.sean, team_id)
      expired = DateTime.add(DateTime.utc_now(), -60, :second)

      Repo.update_all(from(i in TeamInvite, where: i.id == ^invite_id),
        set: [expires_at: expired]
      )

      Sweeper.sweep()
      assert_reply redeem(ctx.kim, invite_id, secret), :error, %{code: "invite_expired"}, @timeout

      Sweeper.sweep(DateTime.add(DateTime.utc_now(), 86_400, :second))
      refute Repo.get(TeamInvite, invite_id)
      refute Repo.exists?(from m in TeamMember, where: m.account_id == ^ctx.kim.account_id)
    end
  end
end
