defmodule ClaudetteRelay.Push.PigeonSender do
  @moduledoc """
  APNs and FCM through Pigeon 2.1 (`Pigeon.APNS` with token-based JWT auth,
  `Pigeon.FCM` with a Goth worker for the service account). One APNs
  dispatcher per environment, because a token belongs to one of them.

  The credentials are in these children's start arguments and state. A crash
  or supervisor report could print them, so `ClaudetteRelay.Push.LogRedaction`
  withholds any log entry that contains them, and any crash report of these
  processes. The APNs key reaching here was already checked
  (`Push.ApnsKey`), so Pigeon never fails on it.

  These children run under `ClaudetteRelay.Push.Supervisor`, and `push/2`
  never raises: an FCM token Goth cannot fetch answers `:auth` before Pigeon
  is asked (Pigeon would raise in its worker), and a dispatcher that is not
  running answers `:not_started` or `:unavailable`.
  """

  @behaviour ClaudetteRelay.Push.Sender

  @apns_production ClaudetteRelay.Push.APNSProduction
  @apns_sandbox ClaudetteRelay.Push.APNSSandbox
  @fcm ClaudetteRelay.Push.FCM
  @goth ClaudetteRelay.Push.Goth
  @timeout_ms 10_000
  @goth_timeout_ms 5_000

  @impl true
  def child_specs(config) do
    apns_children(config[:apns]) ++ fcm_children(config[:fcm])
  end

  defp apns_children(%{key: key, key_identifier: kid, team_id: team}) do
    # Checked again for a configuration set without config/runtime.exs.
    key = ClaudetteRelay.Push.ApnsKey.validate!(key)

    for {name, mode} <- [{@apns_production, :prod}, {@apns_sandbox, :dev}] do
      Supervisor.child_spec(
        {Pigeon.Dispatcher,
         [
           adapter: Pigeon.APNS,
           key: key,
           key_identifier: kid,
           team_id: team,
           mode: mode,
           pool_size: 1,
           name: name
         ]},
        id: name
      )
    end
  end

  defp apns_children(_), do: []

  defp fcm_children(%{service_account: sa, project_id: project} = fcm) do
    # `goth_options` is for tests only (a failing HTTP client); never set
    # from the environment.
    goth = [name: @goth, source: {:service_account, sa}] ++ Map.get(fcm, :goth_options, [])

    [
      {Goth, goth},
      Supervisor.child_spec(
        {Pigeon.Dispatcher,
         [adapter: Pigeon.FCM, auth: @goth, project_id: project, pool_size: 1, name: @fcm]},
        id: @fcm
      )
    ]
  end

  defp fcm_children(_), do: []

  @impl true
  def push(%Pigeon.APNS.Notification{} = n, reg) do
    dispatcher = if reg.environment == "sandbox", do: @apns_sandbox, else: @apns_production
    send_through(dispatcher, n)
  end

  def push(%Pigeon.FCM.Notification{} = n, _reg) do
    case goth_token() do
      :ok -> send_through(@fcm, n)
      :error -> :auth
    end
  end

  defp send_through(dispatcher, n) do
    Pigeon.push(dispatcher, n, timeout: @timeout_ms).response
  catch
    :exit, _ -> :unavailable
  end

  # Pigeon's FCM worker calls `Goth.fetch!/1`, which raises when Google's
  # OAuth endpoint fails; asking first keeps that out of the worker. The
  # token is cached, so the worker's own fetch then reads the cache.
  defp goth_token do
    case Goth.fetch(@goth, @goth_timeout_ms) do
      {:ok, _token} -> :ok
      _ -> :error
    end
  catch
    :exit, _ -> :error
  end
end
