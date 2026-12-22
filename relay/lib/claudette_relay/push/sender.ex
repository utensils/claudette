defmodule ClaudetteRelay.Push.Sender do
  @moduledoc """
  Where wakes go out. A sender takes a built notification
  (`ClaudetteRelay.Push.Notifications`) and the registration it is for, and
  answers with Pigeon's response atom. Two senders exist:

    * `ClaudetteRelay.Push.PigeonSender`: APNs and FCM through Pigeon, with
      the operator's credentials.
    * `ClaudetteRelay.Push.TestSender`: records what would have been sent,
      encoded by Pigeon's own encoders; no network. For tests, CI and the
      end-to-end harness (`RELAY_PUSH_ADAPTER=test`, never in production).
  """

  alias ClaudetteRelay.Capabilities
  alias ClaudetteRelay.Push.{Config, Notifications, TestSender}
  alias ClaudetteRelay.Schemas.PushRegistration

  @doc "Starts what the configured sender needs (connections, OAuth)."
  @callback child_specs(config :: map) :: [Supervisor.child_spec() | {module, term} | module]

  @doc "Sends `notification`; returns Pigeon's response (`:success`, an error atom, ...)."
  @callback push(notification :: struct, PushRegistration.t()) :: atom

  @doc """
  The test sender's table, where the environment allows it
  (`:push_test_sender`). Started beside the other push children, not under
  `Push.Supervisor`, since it holds no credentials and talks to nothing.
  """
  def test_child_specs do
    if Application.get_env(:claudette_relay, :push_test_sender, false),
      do: [TestSender],
      else: []
  end

  @doc """
  The configured sender's children when push is on at boot. They run under
  `ClaudetteRelay.Push.Supervisor`, so a failing provider cannot take the
  relay down.
  """
  def child_specs do
    if Capabilities.enabled?(:push) and Config.sender() != TestSender,
      do: Config.sender().child_specs(Config.get()),
      else: []
  end

  @doc "Builds the wake for `reg` and sends it. `:ok` or `{:error, reason}`."
  def deliver(%PushRegistration{} = reg) do
    reg
    |> build()
    |> Config.sender().push(reg)
    |> normalize()
  end

  @doc "The wake notification for a registration."
  def build(%PushRegistration{platform: "apns", token: token}),
    do: Notifications.apns(token, Config.apns_topic())

  def build(%PushRegistration{platform: "fcm", token: token}), do: Notifications.fcm(token)

  # A token the platform says is gone (APNs 410 Unregistered, a malformed or
  # foreign token, FCM UNREGISTERED) is deleted by the caller.
  @dead [:unregistered, :bad_device_token, :device_token_not_for_topic]

  defp normalize(:success), do: :ok
  defp normalize(response) when response in @dead, do: {:error, :unregistered}
  defp normalize(response) when is_atom(response), do: {:error, response}
  defp normalize(_), do: {:error, :unknown_error}
end
