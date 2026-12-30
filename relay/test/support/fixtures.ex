defmodule ClaudetteRelay.Fixtures do
  @moduledoc "Test data built through the real contexts, playing the client's part."

  alias ClaudetteRelay.{Accounts, Config, Devices, Nonces, Tokens}
  alias ClaudetteRelay.Protocol.{Encoding, Layouts}
  alias ClaudetteRelay.TestDevice

  @doc "An account whose log has `root` as its self-signed root, with device-bound tokens."
  def account_with_root(root \\ TestDevice.new("Root"), name \\ "Sean") do
    account = Accounts.insert_account(name)
    account_bin = bin(account.id)
    {entry, _hash} = TestDevice.entry(root, TestDevice.add_record(root, root, account_bin, 0))
    {:ok, _} = Devices.append(account.id, entry, root: true)
    tokens = Tokens.issue_pair(account.id, root.ed_pub)

    %{
      account: account,
      account_id: account.id,
      account_bin: account_bin,
      root: root,
      tokens: tokens
    }
  end

  @doc "16 raw bytes of a UUID string."
  def bin(uuid), do: uuid |> Encoding.uuid_to_bin() |> elem(1)

  @doc "The raw hash of the account's head."
  def head_hash(account_id) do
    %{hash: hash} = Devices.head(account_id)
    {:ok, raw} = Encoding.decode_b64(hash, 32)
    raw
  end

  @doc "The next add entry (wire form) for `dev`, signed by `signer`."
  def add_entry(account_id, signer, dev, opts \\ []) do
    %{seq: seq} = Devices.head(account_id)

    record =
      TestDevice.add_record(signer, dev, bin(account_id), Keyword.get(opts, :seq, seq + 1),
        prev_hash: Keyword.get(opts, :prev_hash, head_hash(account_id))
      )

    {entry, _} = TestDevice.entry(signer, record)
    entry
  end

  @doc "The next revoke entry (wire form) for `subject`, signed by `signer`."
  def revoke_entry(account_id, signer, subject, opts \\ []) do
    %{seq: seq} = Devices.head(account_id)

    record =
      TestDevice.revoke_record(
        signer,
        subject.ed_pub,
        bin(account_id),
        Keyword.get(opts, :seq, seq + 1),
        prev_hash: Keyword.get(opts, :prev_hash, head_hash(account_id))
      )

    {entry, _} = TestDevice.entry(signer, record)
    entry
  end

  @doc "Adds `dev` to the account (signed by `signer`) and returns device-bound tokens for it."
  def enrol(account_id, signer, dev) do
    {:ok, _} = Devices.append(account_id, add_entry(account_id, signer, dev))
    Tokens.issue_pair(account_id, dev.ed_pub)
  end

  @doc "The token row of an access token string."
  def token_row(%{access_token: access}) do
    {:ok, row} = Tokens.authenticate_access(access)
    row
  end

  @doc "Socket query params (7.2) for `dev`, with a fresh nonce for its access token."
  def socket_params(dev, tokens) do
    row = token_row(tokens)
    nonce = Nonces.issue_socket(row.account_id, dev.ed_pub, row.id)
    msg = Layouts.socket_auth(Config.origin(), nonce, bin(row.account_id), dev.ed_pub)

    %{
      "device_id" => dev.device_id,
      "nonce" => Encoding.b64(nonce),
      "sig" => Encoding.b64(TestDevice.sign(dev, msg))
    }
  end
end
