ExUnit.start()
Ecto.Adapters.SQL.Sandbox.mode(ClaudetteRelay.Repo, :manual)

# The sandbox rolls back mailbox rows but not their bodies on disk: start
# each run with an empty mailbox directory (config/test.exs, under relay/tmp).
File.rm_rf!(Application.fetch_env!(:claudette_relay, :mailbox_dir))
