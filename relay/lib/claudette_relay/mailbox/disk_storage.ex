defmodule ClaudetteRelay.Mailbox.DiskStorage do
  @moduledoc """
  Mailbox bodies as files under `:mailbox_dir` (`RELAY_MAILBOX_DIR` in
  production), one file per item, fanned out by the key's last two
  characters. Directories are 0700 and files 0600. A write goes to a
  temporary name, is synced to disk, and is renamed into place, so a reader
  never sees a partial body and a crash leaves at most a `.tmp` file, which
  `prune_partial/1` deletes.
  """

  @behaviour ClaudetteRelay.Mailbox.Storage

  @partial ".tmp"

  @impl true
  def put(key, data) do
    path = path(key)
    tmp = path <> @partial

    with :ok <- mkdir(dir()),
         :ok <- mkdir(Path.dirname(path)),
         :ok <- write_synced(tmp, data),
         :ok <- File.rename(tmp, path) do
      :ok
    else
      error ->
        _ = File.rm(tmp)
        error
    end
  end

  defp write_synced(tmp, data) do
    with {:ok, io} <- File.open(tmp, [:write, :exclusive, :binary, :raw]) do
      result =
        with :ok <- File.chmod(tmp, 0o600),
             :ok <- :file.write(io, data),
             do: :file.sync(io)

      :ok = File.close(io)
      result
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

  @impl true
  def stale(max_age_s) do
    for {name, _path} <- old_files(max_age_s),
        not String.ends_with?(name, @partial),
        match?({:ok, _}, Ecto.UUID.cast(name)),
        do: name
  end

  @impl true
  def prune_partial(max_age_s) do
    for {name, path} <- old_files(max_age_s), String.ends_with?(name, @partial), reduce: 0 do
      n -> if File.rm(path) == :ok, do: n + 1, else: n
    end
  end

  @impl true
  def check do
    key = Ecto.UUID.generate()

    with :ok <- mkdir(dir()),
         :ok <- put(key, "probe"),
         {:ok, "probe"} <- get(key),
         :ok <- delete(key) do
      :ok
    else
      {:ok, _other} -> {:error, :probe_mismatch}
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

  defp mkdir(path) do
    with :ok <- File.mkdir_p(path), do: File.chmod(path, 0o700)
  end

  # {file name, path} of files older than max_age_s in the fan-out dirs.
  defp old_files(max_age_s) do
    cutoff = System.os_time(:second) - max_age_s

    for path <- Path.wildcard(Path.join([dir(), "*", "*"])),
        {:ok, %File.Stat{type: :regular, mtime: mtime}} <- [File.stat(path, time: :posix)],
        mtime < cutoff,
        do: {Path.basename(path), path}
  end

  # Keys are relay-generated UUIDs; refuse anything else so a key can never
  # name a path outside the directory.
  defp path(key) do
    {:ok, _} = Ecto.UUID.cast(key)
    Path.join([dir(), String.slice(key, -2, 2), key])
  end
end
