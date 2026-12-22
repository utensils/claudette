defmodule ClaudetteRelay.Mailbox.Storage do
  @moduledoc """
  Where mailbox body ciphertexts live (PROTOCOL.md 21). The database holds
  each item's header, signature and wraps; the body, up to 8 MiB, goes
  through this behaviour under a relay-generated key, so another backend (an
  object store) can replace the disk one without touching the context.

  The backend is the `:mailbox_storage` application env (default
  `ClaudetteRelay.Mailbox.DiskStorage`). Keys are relay-generated UUID
  strings, never client input. Bodies are opaque ciphertext: a backend never
  inspects or logs them.
  """

  @doc "Stores `data` under `key`, replacing nothing (keys are fresh)."
  @callback put(key :: String.t(), data :: iodata()) :: :ok | {:error, term()}

  @doc "Reads the bytes stored under `key`."
  @callback get(key :: String.t()) :: {:ok, binary()} | {:error, :not_found | term()}

  @doc "Deletes `key`. Deleting a missing key is not an error."
  @callback delete(key :: String.t()) :: :ok | {:error, term()}

  @doc "Keys of bodies older than `max_age_s` seconds, for the orphan pass."
  @callback stale(max_age_s :: non_neg_integer()) :: [String.t()]

  @doc "Deletes partial writes older than `max_age_s`. Returns how many."
  @callback prune_partial(max_age_s :: non_neg_integer()) :: non_neg_integer()

  @doc "Checks at boot that the backend can write, read and delete."
  @callback check() :: :ok | {:error, term()}

  @doc "The configured backend module."
  def backend,
    do:
      Application.get_env(:claudette_relay, :mailbox_storage, ClaudetteRelay.Mailbox.DiskStorage)

  def put(key, data), do: backend().put(key, data)
  def get(key), do: backend().get(key)
  def delete(key), do: backend().delete(key)
  def stale(max_age_s), do: backend().stale(max_age_s)
  def prune_partial(max_age_s), do: backend().prune_partial(max_age_s)
  def check, do: backend().check()
end
