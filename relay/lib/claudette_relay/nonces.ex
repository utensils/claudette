defmodule ClaudetteRelay.Nonces do
  @moduledoc """
  Single-use server nonces: socket authentication (PROTOCOL.md 7.2) and
  device-signed token operations (5.4). Only hashes are stored. `consume/2`
  deletes the row and returns it in one statement, so a nonce is used at most
  once even under concurrent use.
  """

  import Ecto.Query

  alias ClaudetteRelay.{Config, Repo}
  alias ClaudetteRelay.Protocol.{Encoding, Keys}
  alias ClaudetteRelay.Schemas.Nonce

  @doc "Issues a socket nonce bound to an access token. Returns the raw 32 bytes."
  def issue_socket(account_id, device_id, token_id) do
    insert("socket", account_id, device_id, token_id, Config.timeout(:socket_nonce_ttl_s))
  end

  @doc """
  Issues a token-operation nonce for (`account_id`, `device_id`), keeping at
  most `token_nonces_per_device` outstanding: the oldest are evicted. Works for
  unknown devices too, so the endpoint reveals nothing.
  """
  def issue_token_op(account_id, device_id) do
    nonce = insert("token_op", account_id, device_id, nil, Config.timeout(:token_nonce_ttl_s))
    keep = Config.policy(:token_nonces_per_device)

    stale =
      from n in Nonce,
        where:
          n.purpose == "token_op" and n.account_id == ^account_id and n.device_id == ^device_id,
        order_by: [desc: n.inserted_at, desc: n.id],
        offset: ^keep,
        select: n.id

    Repo.delete_all(from n in Nonce, where: n.id in subquery(stale))
    nonce
  end

  @doc """
  Consumes a nonce of `purpose`. Returns `{:ok, %Nonce{}}` only if it existed
  and had not expired; it is gone afterwards either way.
  """
  def consume(purpose, <<_::binary-size(32)>> = nonce) do
    hash = Keys.sha256(nonce)

    query =
      from n in Nonce, where: n.nonce_hash == ^hash and n.purpose == ^purpose, select: n

    case Repo.delete_all(query) do
      {1, [row]} ->
        if DateTime.compare(row.expires_at, DateTime.utc_now()) == :gt,
          do: {:ok, row},
          else: :error

      _ ->
        :error
    end
  end

  def consume(_purpose, _nonce), do: :error

  defp insert(purpose, account_id, device_id, token_id, ttl) do
    nonce = Keys.random(32)
    now = DateTime.utc_now()

    Repo.insert!(%Nonce{
      id: Encoding.new_id(),
      purpose: purpose,
      nonce_hash: Keys.sha256(nonce),
      account_id: account_id,
      device_id: device_id,
      token_id: token_id,
      expires_at: DateTime.add(now, ttl, :second),
      inserted_at: now
    })

    nonce
  end
end
