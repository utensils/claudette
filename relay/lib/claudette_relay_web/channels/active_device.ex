defmodule ClaudetteRelayWeb.ActiveDevice do
  @moduledoc """
  Re-checks the device of an open control socket (PROTOCOL.md 6.5).

  The socket is authenticated once, at connect, and outlives its access
  token; a revoke closes it only as a side effect (`Devices.revoked/2`),
  which may have failed. So every join, and every event of the device
  channel, asks here first, and `UserSocket` asks now and then for a socket
  that only listens.

  A lookup that fails (the database is unreachable) is neither answer. The
  event or join is not served, and the socket is dropped **without** a reply:
  the client then reconnects with backoff and joins again. A join error would
  not do, because the client forgets a topic whose join was refused.
  """

  require Logger

  alias ClaudetteRelay.Devices
  alias ClaudetteRelay.Realtime.Notify
  alias ClaudetteRelayWeb.Errors

  @doc "Whether the socket's device is `:active` or `:inactive`, or `:unavailable` if the lookup failed."
  def check(%Phoenix.Socket{assigns: %{account_id: account_id, device_id: device_id}}) do
    case lookup(fn -> Devices.active_in_account?(account_id, device_id) end) do
      {:ok, true} -> :active
      {:ok, false} -> :inactive
      :unavailable -> :unavailable
    end
  end

  defp lookup(fun) do
    {:ok, fun.()}
  rescue
    e -> unavailable(inspect(e.__struct__))
  catch
    :exit, _reason -> unavailable("exit")
  end

  defp unavailable(kind) do
    Logger.warning("a lookup for a control socket failed (#{kind})")
    :unavailable
  end

  @doc "The Channels error for an inactive device."
  def error, do: Errors.channel(:device_revoked)

  @doc "Closes the device's sockets with 4010, as the revoke should have done."
  def close(%Phoenix.Socket{assigns: %{family_id: family_id}}),
    do: Notify.disconnect_families([family_id])

  @doc "Drops this socket only, with 1013 (`UserSocket`). Not a revocation."
  def drop(%Phoenix.Socket{transport_pid: pid}), do: send(pid, :device_check_unavailable)

  @doc """
  For `join/3`: `:ok`, or a join error after telling the transport to close.
  `UserSocket` never sends the error of an `:unavailable` check.
  """
  def check_join(socket) do
    case check(socket) do
      :active ->
        :ok

      :inactive ->
        close(socket)
        {:error, error()}

      :unavailable ->
        refuse_unavailable(socket)
    end
  end

  @doc """
  Another lookup `join/3` depends on: `{:ok, fun.()}`, or if it fails what
  `check_join/1` does then. An uncaught raise would reach the client as a
  refused join.
  """
  def join_lookup(socket, fun) do
    with :unavailable <- lookup(fun), do: refuse_unavailable(socket)
  end

  defp refuse_unavailable(socket) do
    drop(socket)
    {:error, %{reason: "unavailable"}}
  end
end
