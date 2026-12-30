# The reader.js test needs Node or Bun. Without either it is skipped locally,
# never in CI (CI is set there), where a missing runtime fails it.
js? = System.find_executable("node") || System.find_executable("bun") || System.get_env("CI")
ExUnit.start(exclude: if(js?, do: [], else: [:js]))
Ecto.Adapters.SQL.Sandbox.mode(ClaudetteRelay.Repo, :manual)

# The sandbox rolls back mailbox rows but not their bodies on disk: start
# each run with an empty mailbox directory (config/test.exs, under relay/tmp).
File.rm_rf!(Application.fetch_env!(:claudette_relay, :mailbox_dir))
