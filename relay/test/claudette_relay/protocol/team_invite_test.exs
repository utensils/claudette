defmodule ClaudetteRelay.Protocol.TeamInviteTest do
  @moduledoc """
  The `team-invite` layout (PROTOCOL.md 12.3). Section 19 has no vector for
  it yet; the one below was computed with device A by this implementation and
  pins the layout until the protocol document gains its own.
  """
  use ExUnit.Case, async: true

  alias ClaudetteRelay.Protocol.{Keys, Layouts}
  alias ClaudetteRelay.TestDevice

  @origin "https://relay.example.com"
  @invite_id Base.decode16!("0190F5A6000070008000000000000004")
  @team_id Base.decode16!("0190F5A6000070008000000000000001")
  @account Base.decode16!("0190F5A27C3E7B1A9D2E3F4A5B6C7D8E")
  @expires_at 1_765_904_920_000

  defp hex(s), do: s |> String.replace(~r/\s+/, "") |> Base.decode16!(case: :lower)

  defp link_record(a, opts \\ []) do
    Layouts.team_invite(
      @origin,
      @invite_id,
      @team_id,
      @account,
      a.ed_pub,
      Keyword.get(opts, :target, <<0::128>>),
      Keyword.get(opts, :secret_hash, Keys.sha256(:binary.copy(<<0xCC>>, 32))),
      @expires_at
    )
  end

  test "a link invite by device A (secret = 32 bytes of 0xcc), 194 bytes" do
    a = TestDevice.a()
    record = link_record(a)

    assert record ==
             hex("""
             636c617564657474652d72656c6179007465616d2d696e7669746500763100
             001968747470733a2f2f72656c61792e6578616d706c652e636f6d
             0190f5a6000070008000000000000004 0190f5a6000070008000000000000001
             0190f5a27c3e7b1a9d2e3f4a5b6c7d8e
             03a107bff3ce10be1d70dd18e74bc09967e4d6309ba50d5f1ddc8664125531b8
             00000000000000000000000000000000
             c2f480d4dda9f4522b9f6d590011636d904accfe59f12f9d66a0221c2558e3a2
             0000019b2822adc0
             """)

    sig = TestDevice.sign(a, record)

    assert sig ==
             hex("""
             93d56a9044e90ed96bf12d6b9381792b7679d773fbb7e10bda4dcca0b74e0abc
             6e4249f940dd613a3fa45c1605089847a853c3ad81ccf27075061a84f0f6ee0d
             """)

    assert Keys.verify(record, sig, a.ed_pub)

    assert {:ok, parsed} = Layouts.parse_team_invite(record)
    assert parsed.origin == @origin
    assert parsed.invite_id == @invite_id
    assert parsed.team_id == @team_id
    assert parsed.inviter_account_id == @account
    assert parsed.inviter_device_id == a.ed_pub
    assert parsed.target_account_id == nil
    assert parsed.secret_hash == Keys.sha256(:binary.copy(<<0xCC>>, 32))
    assert parsed.expires_at == @expires_at
  end

  test "a targeted invite parses with its target and no secret hash" do
    target = Base.decode16!("0190F5A7000070008000000000000009")
    record = link_record(TestDevice.a(), target: target, secret_hash: <<0::256>>)

    assert {:ok, %{target_account_id: ^target, secret_hash: nil}} =
             Layouts.parse_team_invite(record)
  end

  test "parsing is exact" do
    a = TestDevice.a()
    record = link_record(a)

    # A trailing byte, a truncated record, a wrong prefix.
    assert Layouts.parse_team_invite(record <> <<0>>) == :error
    assert Layouts.parse_team_invite(binary_part(record, 0, byte_size(record) - 1)) == :error

    assert Layouts.parse_team_invite(
             Layouts.prefix("team-invitf") <>
               binary_part(record, 31, byte_size(record) - 31)
           ) == :error

    # Exactly one of target and secret hash: neither, or both, is refused.
    assert Layouts.parse_team_invite(link_record(a, secret_hash: <<0::256>>)) == :error

    assert Layouts.parse_team_invite(link_record(a, target: :binary.copy(<<1>>, 16))) ==
             :error
  end
end
