//! Parser for the macOS `KERN_PROCARGS2` sysctl buffer. Kept OS-independent
//! so its tests run everywhere.
//!
//! Layout: a native-endian `i32` argc, the executable path (NUL-terminated),
//! NUL padding, then argc NUL-terminated argv strings, then the
//! environment block (`KEY=VALUE` strings) and more. Only the first argc
//! strings are argv; anything after them is environment and must never be
//! returned.

/// Upper bound on argv entries kept, whatever argc claims.
const MAX_ARGS: usize = 1024;

pub(super) fn parse_procargs2(buf: &[u8]) -> Vec<String> {
    let Some(argc_bytes) = buf.get(..4) else {
        return Vec::new();
    };
    let argc = i32::from_ne_bytes(argc_bytes.try_into().expect("4 bytes"));
    let Ok(argc) = usize::try_from(argc) else {
        return Vec::new();
    };
    let argc = argc.min(MAX_ARGS);
    let mut rest = &buf[4..];

    // Skip the exec path, then the NUL padding after it.
    let Some(end) = rest.iter().position(|&b| b == 0) else {
        return Vec::new();
    };
    rest = &rest[end..];
    let start = rest.iter().position(|&b| b != 0).unwrap_or(rest.len());
    rest = &rest[start..];

    let mut argv = Vec::with_capacity(argc);
    for _ in 0..argc {
        if rest.is_empty() {
            break;
        }
        let end = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
        argv.push(String::from_utf8_lossy(&rest[..end]).into_owned());
        rest = rest.get(end + 1..).unwrap_or(&[]);
    }
    argv
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buf(argc: i32, exec: &str, pad: usize, strings: &[&str]) -> Vec<u8> {
        let mut b = argc.to_ne_bytes().to_vec();
        b.extend_from_slice(exec.as_bytes());
        b.push(0);
        b.extend(std::iter::repeat_n(0u8, pad));
        for s in strings {
            b.extend_from_slice(s.as_bytes());
            b.push(0);
        }
        b
    }

    #[test]
    fn stops_at_argc_and_never_returns_env() {
        let b = buf(
            3,
            "/usr/local/bin/codex",
            7,
            &[
                "codex",
                "exec",
                "",
                "SECRET_TOKEN=hunter2",
                "PATH=/usr/bin",
                "ptr_munge=",
            ],
        );
        let argv = parse_procargs2(&b);
        assert_eq!(argv, vec!["codex", "exec", ""]);
        assert!(argv.iter().all(|a| !a.contains('=')));
    }

    #[test]
    fn no_padding() {
        let b = buf(2, "/bin/sleep", 0, &["sleep", "30", "HOME=/x"]);
        assert_eq!(parse_procargs2(&b), vec!["sleep", "30"]);
    }

    #[test]
    fn truncated_or_garbage() {
        assert!(parse_procargs2(&[]).is_empty());
        assert!(parse_procargs2(&[1, 0]).is_empty());
        assert!(parse_procargs2(&buf(-1, "/x", 0, &["a"])).is_empty());
        // Exec path with no terminator.
        let mut b = 1i32.to_ne_bytes().to_vec();
        b.extend_from_slice(b"/bin/x");
        assert!(parse_procargs2(&b).is_empty());
        // argc larger than what is there.
        assert_eq!(
            parse_procargs2(&buf(5, "/x", 2, &["a", "b"])),
            vec!["a", "b"]
        );
        // Last arg unterminated.
        let mut b = buf(2, "/x", 1, &["a"]);
        b.extend_from_slice(b"bc");
        assert_eq!(parse_procargs2(&b), vec!["a", "bc"]);
    }
}
