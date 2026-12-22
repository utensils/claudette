defmodule ClaudetteRelay.DevicesTest do
  @moduledoc "Device log validation on append (PROTOCOL.md 6.3), one test per rule."
  use ClaudetteRelay.RelayCase

  alias ClaudetteRelay.{Accounts, Devices}

  setup do
    Fixtures.account_with_root()
  end

  test "a valid chain appends and moves the head", %{account_id: id, root: root} do
    dev = TestDevice.new("Laptop")
    assert {:ok, %{head: %{seq: 1}}} = Devices.append(id, add_entry(id, root, dev))
    assert Devices.active_device(dev.ed_pub).account_id == id
    assert length(Devices.entries(id)) == 2
  end

  test "root: seq 0 must be a self-signed add", %{root: _root} do
    account = Accounts.insert_account("Kim")
    a = TestDevice.new()
    b = TestDevice.new()
    bin = bin(account.id)

    {cross, _} = TestDevice.entry(a, TestDevice.add_record(a, b, bin, 0))
    assert {:error, :device_log_invalid} = Devices.append(account.id, cross, root: true)

    {ok, _} = TestDevice.entry(a, TestDevice.add_record(a, a, bin, 0))
    assert {:ok, _} = Devices.append(account.id, ok, root: true)
    assert {:error, :log_not_empty} = Devices.append(account.id, ok, root: true)
  end

  test "rollback or fork: a seq that is not the current length is refused", %{
    account_id: id,
    root: root
  } do
    dev = TestDevice.new()
    root_hash = Fixtures.head_hash(id)
    entry = add_entry(id, root, dev)
    assert {:ok, _} = Devices.append(id, entry)

    # A real fork: a second seq 1 branching from the root. The seq check
    # answers before the hash chain or the unique index could.
    other = TestDevice.new()
    branch = add_entry(id, root, other, seq: 1, prev_hash: root_hash)
    assert {:error, :seq_conflict} = Devices.append(id, branch)

    # Replaying an old seq (a fork at seq 1) and skipping ahead both conflict.
    fork = add_entry(id, root, other, seq: 1, prev_hash: Fixtures.head_hash(id))
    assert {:error, :seq_conflict} = Devices.append(id, fork)
    ahead = add_entry(id, root, other, seq: 5)
    assert {:error, :seq_conflict} = Devices.append(id, ahead)
  end

  test "a root post re-checks the poster's token under the account lock" do
    account = ClaudetteRelay.Accounts.insert_account("Sean")
    pre = ClaudetteRelay.Tokens.issue_pair(account.id, nil)
    {:ok, row} = ClaudetteRelay.Tokens.authenticate_access(pre.access_token)
    # A recovery committed after the request was authenticated.
    ClaudetteRelay.Tokens.revoke_account_quietly(account.id)
    dev = TestDevice.new()

    {entry, _} =
      TestDevice.entry(dev, TestDevice.add_record(dev, dev, Fixtures.bin(account.id), 0))

    assert {:error, :token_revoked} =
             Devices.append(account.id, entry, root: true, token_id: row.id)

    assert Devices.head(account.id) == nil
  end

  test "a broken hash chain is refused", %{account_id: id, root: root} do
    entry = add_entry(id, root, TestDevice.new(), prev_hash: :binary.copy(<<7>>, 32))
    assert {:error, :device_log_invalid} = Devices.append(id, entry)
  end

  test "a bad signature is refused", %{account_id: id, root: root} do
    entry = add_entry(id, root, TestDevice.new())
    {:ok, sig} = Encoding.decode_b64(entry["signature"], 64)
    <<first, rest::binary>> = sig
    tampered = %{entry | "signature" => Encoding.b64(<<Bitwise.bxor(first, 1), rest::binary>>)}
    assert {:error, :device_log_invalid} = Devices.append(id, tampered)
  end

  test "the signer must be active: an outsider cannot add a key", %{account_id: id} do
    outsider = TestDevice.new("Outsider")
    entry = add_entry(id, outsider, TestDevice.new())
    assert {:error, :device_log_invalid} = Devices.append(id, entry)
  end

  test "a revoked device can no longer sign", %{account_id: id, root: root} do
    dev = TestDevice.new()
    Fixtures.enrol(id, root, dev)
    assert {:ok, _} = Devices.append(id, revoke_entry(id, root, dev))

    assert {:error, :device_log_invalid} =
             Devices.append(id, add_entry(id, dev, TestDevice.new()))
  end

  test "a revoked key can never return", %{account_id: id, root: root} do
    dev = TestDevice.new()
    Fixtures.enrol(id, root, dev)
    assert {:ok, _} = Devices.append(id, revoke_entry(id, root, dev))
    assert {:error, :device_log_invalid} = Devices.append(id, add_entry(id, root, dev))
  end

  test "the binding signature must verify", %{account_id: id, root: root} do
    dev = TestDevice.new()
    %{seq: seq} = Devices.head(id)

    record =
      TestDevice.add_record(root, dev, bin(id), seq + 1,
        prev_hash: Fixtures.head_hash(id),
        binding_sig: TestDevice.binding_sig(TestDevice.new())
      )

    {entry, _} = TestDevice.entry(root, record)
    assert {:error, :device_log_invalid} = Devices.append(id, entry)
  end

  test "a weak X25519 key is refused", %{account_id: id, root: root} do
    weak = %{TestDevice.new() | x_pub: <<0::256>>}
    assert {:error, :device_log_invalid} = Devices.append(id, add_entry(id, root, weak))
  end

  test "the last active device cannot be revoked", %{account_id: id, root: root} do
    assert {:error, :device_log_invalid} = Devices.append(id, revoke_entry(id, root, root))
  end

  test "an entry for another account is refused", %{account_id: id, root: root} do
    %{seq: seq} = Devices.head(id)
    other = bin(Ecto.UUID.generate())

    record =
      TestDevice.add_record(root, TestDevice.new(), other, seq + 1,
        prev_hash: Fixtures.head_hash(id)
      )

    {entry, _} = TestDevice.entry(root, record)
    assert {:error, :device_log_invalid} = Devices.append(id, entry)
  end

  test "a JSON seq that differs from the record is refused", %{account_id: id, root: root} do
    entry = add_entry(id, root, TestDevice.new())
    assert {:error, :device_log_invalid} = Devices.append(id, %{entry | "seq" => 9})
  end
end
