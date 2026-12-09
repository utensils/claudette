defmodule ClaudetteRelay.InviteCliTest do
  use ClaudetteRelay.DataCase, async: true

  alias ClaudetteRelay.{Accounts, InviteCli, Repo}
  alias ClaudetteRelay.Schemas.Invite

  test "defaults: one use, seven days" do
    assert {:ok, line} = InviteCli.run([])
    assert [_, code] = Regex.run(~r/Invite code: (\S+)/, line)
    assert code =~ ~r/^[0-9A-Z]{4}(-[0-9A-Z]{4}){3}$/
    assert %Invite{uses_left: 1} = invite = Repo.one(Invite)
    assert_in_delta DateTime.diff(invite.expires_at, DateTime.utc_now()), 7 * 86_400, 5
  end

  test "uses and expiry" do
    assert {:ok, _} = InviteCli.run(["--uses", "3", "--expires-in", "12h"])
    invite = Repo.one(Invite)
    assert invite.uses_left == 3
    assert_in_delta DateTime.diff(invite.expires_at, DateTime.utc_now()), 12 * 3600, 5
  end

  test "a recovery code for an existing account" do
    account = Accounts.insert_account("Sean")
    assert {:ok, line} = InviteCli.run(["--recover", account.id])
    assert line =~ "Recovery code for account #{account.id}"
    assert Repo.one(Invite).recover_account_id == account.id
  end

  test "bad input is refused with a message, and nothing is created" do
    assert {:error, _} = InviteCli.run(["--recover", "not-a-uuid"])

    assert {:error, "no account with id " <> _} =
             InviteCli.run(["--recover", Ecto.UUID.generate()])

    assert {:error, _} = InviteCli.run(["--uses", "0"])
    assert {:error, _} = InviteCli.run(["--expires-in", "soon"])
    assert {:error, _} = InviteCli.run(["--bogus"])
    assert Repo.aggregate(Invite, :count) == 0
  end
end
