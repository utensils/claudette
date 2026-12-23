//! Machine-scoped ids. Two machines can hold the same workspace, chat or
//! path (a cloned data directory, one user name on two Macs), so every row
//! from a paired machine carries its connection in the id itself. A tagged
//! id never matches a local database row, and a tagged worktree is not a
//! path, so a command that is not routed fails instead of acting here.

const PREFIX: &str = "claudette-remote:";

pub fn tag(conn: &str, raw: &str) -> String {
    format!("{PREFIX}{conn}:{raw}")
}

/// `(connection, id on that machine)`.
pub fn split(id: &str) -> Option<(&str, &str)> {
    id.strip_prefix(PREFIX)?.split_once(':')
}

pub fn is_remote(id: &str) -> bool {
    id.starts_with(PREFIX)
}

pub fn conn(id: &str) -> Option<&str> {
    split(id).map(|(conn, _)| conn)
}

/// Whether `id` belongs to `conn`.
pub fn on(id: &str, conn: &str) -> bool {
    self::conn(id) == Some(conn)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_id_on_two_machines_stays_apart() {
        let (a, b) = (tag("one", "ws"), tag("two", "ws"));
        assert_ne!(a, b);
        assert_eq!(split(&a), Some(("one", "ws")));
        assert!(on(&b, "two") && !on(&b, "one"));
        assert!(!is_remote("ws") && split("ws").is_none());
        // Paths keep their own colons, and are never usable as local paths.
        let path = tag("one", "C:\\work\\x");
        assert_eq!(split(&path), Some(("one", "C:\\work\\x")));
        assert!(!std::path::Path::new(&tag("one", "/tmp/x")).is_absolute());
    }
}
