//! Seed believable factories into a dev instance's database, without
//! running any model. Debug builds only.
//!
//! ```text
//! make dev ARGS=--new            # prints CLAUDETTE_DATA_DIR
//! cargo run -p claudette --example factory_seed -- seed  <data dir>/claudette.db <throwaway git repo>
//! cargo run -p claudette --example factory_seed -- rearm <data dir>/claudette.db
//! ```
//!
//! Then reload the webview (Cmd+R). The database must be inside a dev
//! launcher sandbox (`${TMPDIR:-/tmp}/claudette-dev/`); anything else is
//! refused, so the real `claudette.db` is out of reach. See
//! `claudette::factory::dev_seed` for what is written and why no agent can
//! start in a seeded workspace.

#[cfg(not(debug_assertions))]
fn main() {
    eprintln!("factory_seed is a debug-only tool; run it without --release");
    std::process::exit(2);
}

#[cfg(debug_assertions)]
fn main() {
    use std::path::{Path, PathBuf};

    fn sandbox_roots() -> Vec<PathBuf> {
        let mut roots = vec![std::env::temp_dir().join("claudette-dev")];
        if let Some(tmp) = std::env::var_os("TMPDIR") {
            roots.push(PathBuf::from(tmp).join("claudette-dev"));
        }
        roots.push(PathBuf::from("/tmp/claudette-dev"));
        roots
            .into_iter()
            .filter_map(|r| r.canonicalize().ok())
            .collect()
    }

    fn checked_db(arg: Option<String>) -> PathBuf {
        let Some(arg) = arg else { usage() };
        let path = Path::new(&arg);
        let Ok(real) = path.canonicalize() else {
            fail(&format!("{arg}: no such database (start the app first)"));
        };
        if !sandbox_roots().iter().any(|root| real.starts_with(root)) {
            fail(&format!(
                "{arg} is not inside a dev sandbox (${{TMPDIR:-/tmp}}/claudette-dev/); refusing"
            ));
        }
        real
    }

    fn usage() -> ! {
        fail(
            "usage: factory_seed seed <claudette.db> <repo path> | factory_seed rearm|hold <claudette.db>",
        )
    }

    fn fail(msg: &str) -> ! {
        eprintln!("factory_seed: {msg}");
        std::process::exit(2);
    }

    let mut args = std::env::args().skip(1);
    let cmd = args.next();
    let db_path = checked_db(args.next());
    let db = claudette::db::Database::open(&db_path)
        .unwrap_or_else(|e| fail(&format!("open {}: {e}", db_path.display())));
    match cmd.as_deref() {
        Some("seed") => {
            let Some(repo) = args.next() else { usage() };
            match claudette::factory::dev_seed::seed(&db, &repo) {
                Ok(s) => println!(
                    "seeded: active {} ({}), completed {}, archived {}; repository {}",
                    s.active.name, s.active.id, s.completed.id, s.archived.id, s.repository_id
                ),
                Err(e) => fail(&e),
            }
        }
        Some("hold") => match claudette::factory::dev_seed::hold(&db) {
            Ok(held) => println!("lead wakes held: {held}"),
            Err(e) => fail(&e),
        },
        Some("rearm") => match claudette::factory::dev_seed::rearm(&db) {
            Ok(n) => println!("rearmed {n} run(s)"),
            Err(e) => fail(&e),
        },
        _ => usage(),
    }
}
