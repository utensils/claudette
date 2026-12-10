defmodule ClaudetteRelay.Mailbox.DiskStorage do
  @moduledoc """
  Mailbox bodies as files under `:mailbox_dir` (`RELAY_MAILBOX_DIR` in
  production), one file per item, fanned out by the key's last two
  characters. A write goes to a temporary name first and is renamed into
  place, so a reader never sees a partial body.
  """

  @behaviour ClaudetteRelay.Mailbox.Storage

  @impl true
  def put(key, data) do
    path = path(key)
    tmp = path <> ".tmp"

    with :ok <- File.mkdir_p(Path.dirname(path)),
         :ok <- File.write(tmp, data),
         :ok <- File.rename(tmp, path) do
      :ok
    else
      error ->
        _ = File.rm(tmp)
        error
    end
  end

  @impl true
  def get(key) do
    case File.read(path(key)) do
      {:ok, data} -> {:ok, data}
      {:error, :enoent} -> {:error, :not_found}
      error -> error
    end
  end

  @impl true
  def delete(key) do
    case File.rm(path(key)) do
      :ok -> :ok
      {:error, :enoent} -> :ok
      error -> error
    end
  end

  @doc "The directory bodies are stored in."
  def dir do
    case Application.get_env(:claudette_relay, :mailbox_dir) do
      nil -> raise "the mailbox storage directory (:mailbox_dir, RELAY_MAILBOX_DIR) is not set"
      dir -> Path.expand(dir)
    end
  end

  # Keys are relay-generated UUIDs; refuse anything else so a key can never
  # name a path outside the directory.
  defp path(key) do
    {:ok, _} = Ecto.UUID.cast(key)
    Path.join([dir(), String.slice(key, -2, 2), key])
  end
end
