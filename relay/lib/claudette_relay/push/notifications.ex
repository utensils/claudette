defmodule ClaudetteRelay.Push.Notifications do
  @moduledoc """
  The only pushes the relay sends (PROTOCOL.md 13.2): a content-free wake.

  The payload is a fixed marker: an APNs background notification
  `{"aps": {"content-available": 1}}`, or an FCM data message
  `{"t": "wake"}`. Nothing about the device, account, session, workspace or
  guest goes in, and no argument here could put it there: the only inputs
  are the platform token (the address), the APNs environment and the
  operator's APNs topic (the app's bundle id).
  """

  alias Pigeon.APNS.Notification, as: APNS
  alias Pigeon.FCM.Notification, as: FCM

  @apns_payload %{"aps" => %{"content-available" => 1}}
  @fcm_data %{"t" => "wake"}
  # A wake older than this is not worth delivering.
  @ttl_s 300

  @doc "The APNs payload, exactly."
  def apns_payload, do: @apns_payload

  @doc "The FCM data, exactly."
  def fcm_data, do: @fcm_data

  @doc "A background wake for an APNs device token."
  def apns(token, topic, now_s \\ System.system_time(:second)) do
    %APNS{
      device_token: token,
      topic: topic,
      # Background pushes must be type "background" with priority 5.
      push_type: "background",
      priority: 5,
      expiration: now_s + @ttl_s,
      collapse_id: "wake",
      payload: @apns_payload
    }
  end

  @doc "A data-only wake for an FCM registration token."
  def fcm(token) do
    notification = FCM.new({:token, token}, nil, @fcm_data)

    %{
      notification
      | android: %{"priority" => "high", "ttl" => "#{@ttl_s}s", "collapse_key" => "wake"}
    }
  end
end
