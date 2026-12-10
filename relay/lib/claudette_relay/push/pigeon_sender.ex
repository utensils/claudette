defmodule ClaudetteRelay.Push.PigeonSender do
  @moduledoc """
  APNs and FCM through Pigeon 2.1 (`Pigeon.APNS` with token-based JWT auth,
  `Pigeon.FCM` with a Goth worker for the service account). One APNs
  dispatcher per environment, because a token belongs to one of them.

  The credentials are in these children's start arguments and state. A crash
  or supervisor report could print them, so `ClaudetteRelay.Push.LogRedaction`
  withholds any log entry that contains them, and any crash report of these
  processes.
  """

  @behaviour ClaudetteRelay.Push.Sender

  @apns_production ClaudetteRelay.Push.APNSProduction
  @apns_sandbox ClaudetteRelay.Push.APNSSandbox
  @fcm ClaudetteRelay.Push.FCM
  @goth ClaudetteRelay.Push.Goth
  @timeout_ms 10_000

  @impl true
  def child_specs(config) do
    apns_children(config[:apns]) ++ fcm_children(config[:fcm])
  end

  defp apns_children(%{key: key, key_identifier: kid, team_id: team}) do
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

  defp fcm_children(%{service_account: sa, project_id: project}) do
    [
      {Goth, name: @goth, source: {:service_account, sa}},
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
    Pigeon.push(dispatcher, n, timeout: @timeout_ms).response
  end

  def push(%Pigeon.FCM.Notification{} = n, _reg),
    do: Pigeon.push(@fcm, n, timeout: @timeout_ms).response
end
