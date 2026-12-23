# Automation commands

One request per line, `{"id": 1, "cmd": "state", "params": {}}`; one reply per
line. `scripts/debug.sh <cmd> [params]` does this. The verbs are fixed (no code
execution) and defined in `src-egui/src/debug_*.rs`; read the source for one
that is not listed here or does not behave as described.

"Current chat" means the active session of the selected workspace.

## Read

| cmd | params | returns |
|-----|--------|---------|
| `ping` | | pid, version |
| `state` | | view, center pane, selected workspace and session, theme, sidebars, counts, frame timings, editor and explorer state |
| `list_workspaces` | | id, name, repo_id, branch, status |
| `settings_state`, `factory_state`, `documents_state`, `scheduler_state`, `remote_state`, `os_state` | | that area's state |
| `terminal_snapshot` | `wait_for`, `timeout_ms` | rows of the active pane, or wait for text |

## Navigate

| cmd | params |
|-----|--------|
| `select_dashboard`, `open_usage`, `open_command_palette`, `open_fuzzy_finder`, `close_overlays`, `close_settings`, `close_viewer` | |
| `select_workspace` | `workspace_id` |
| `select_session` | `session_id` (in the selected workspace) |
| `open_settings` | `section` |
| `settings_search` | `query`, `modified_only` |
| `open_metric` | `kind`: sessions, success, commits, churn, cost, tokens |
| `set_theme` | `theme_id` |
| `set_left_sidebar`, `set_right_sidebar` | `visible` |
| `select_right_tab` | `tab`: files, changes, agents |
| `open_file` | `path` (in the selected workspace) |
| `editor_focus` | |
| `open_diff`, `diff_mode`, `git_op`, `load_checkpoints`, `open_checkpoint`, `open_checkpoint_diff`, `restore_checkpoint` | see `debug_review.rs` |
| `open_terminal`, `terminal_close_pane` | |
| `terminal_split` | `direction`: horizontal, vertical |
| `terminal_send` | `text` (include `\n` to run it) |
| `open_scheduler` | `view` |
| `open_portfolio`, `open_factory_setup` | `repo_id` |
| `open_factory` | `factory_id`, `tab` |
| `factory_tab`, `open_task`, `close_drawer` | `tab`, `task_id` |
| `open_documents`, `open_decisions`, `open_document`, ... | see `debug_documents.rs` |
| `open_shortcuts`, `close_shortcuts`, `toast`, `open_modal`, `menu_command`, `rebind`, `notify` | see `debug_os.rs` |

## Chat

These act on the current chat. **`chat_send` runs a real model.**

| cmd | params |
|-----|--------|
| `chat_send` | `text` |
| `chat_stop`, `chat_new`, `chat_close` | |
| `chat_rename` | `name` |
| `chat_reply` | answers a pending prompt; see `debug_remote.rs` |

## Input and timing

| cmd | params |
|-----|--------|
| `inject` | `text`, `paste`, `key` with `mods` (cmd, shift, alt, ctrl), `x`/`y` with `click`, `right` or `scroll`, `hold_file` |
| `scroll_transcript` | `offset` |
| `wait_frames` | `count` |
| `window` | raise, size and move the window; see `window_command` |
| `inject_transcript`, `clear_injected_transcript` | `messages` (`role`, `content`) or `from_db`; display only, nothing is saved |
| `bench_scroll`, `bench_wheel`, `frame_log_start`, `frame_log_stop` | see `scripts/bench-baseline.sh` |

## Seeding (debug builds only)

| cmd | params |
|-----|--------|
| `seed_documents` | `workspace_id` |
| `seed_factories` | `repo_path`: a throwaway git repository |
