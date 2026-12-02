//! `claudette agent …` — track commands an agent runs as child runs of its
//! chat. Logic lives in `crate::agent_run`.

use clap::Subcommand;

use crate::agent_run;

#[derive(Subcommand, Debug, PartialEq, Eq)]
pub enum Action {
    /// Run a command as a tracked child run of the chat it was started
    /// from. Output, stdin and exit code pass through unchanged; outside
    /// a Claudette chat (or when the app is not running) the command just
    /// runs. Example: `claudette agent run --name review -- codex exec "review"`
    Run {
        /// Label shown for the run in Claudette.
        #[arg(long)]
        name: Option<String>,
        /// The command and its arguments. Put `--` before it so its own
        /// flags are not read as `claudette` flags.
        #[arg(
            required = true,
            trailing_var_arg = true,
            allow_hyphen_values = true,
            value_name = "COMMAND"
        )]
        command: Vec<String>,
    },

    /// Post a one-line summary for a tracked run. Defaults to the run
    /// this command is running under (`CLAUDETTE_CHILD_RUN_ID`); does
    /// nothing outside a tracked run.
    Report {
        /// Run id; defaults to `CLAUDETTE_CHILD_RUN_ID`.
        #[arg(long)]
        id: Option<String>,
        /// Summary text (words are joined with spaces; at most 512
        /// characters are kept).
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
        summary: Vec<String>,
    },
}

/// Returns the process exit code.
pub async fn run(action: Action) -> i32 {
    match action {
        Action::Run { name, command } => agent_run::run(name, command).await,
        Action::Report { id, summary } => agent_run::report(id, &summary.join(" ")).await,
    }
}
