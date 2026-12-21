//! The log: a stderr subscriber, `info` unless `RUST_LOG` says otherwise. `docker compose logs` reads it.
//! Log statements never carry a token, an HA1, a secret or a password (the test below greps for it).

use tracing_subscriber::{EnvFilter, fmt::MakeWriter};

fn filter(spec: Option<&str>) -> EnvFilter {
    spec.and_then(|s| EnvFilter::try_new(s).ok())
        .unwrap_or_else(|| EnvFilter::new("info"))
}

fn subscriber<W>(spec: Option<&str>, writer: W) -> impl tracing::Subscriber + Send + Sync
where
    W: for<'a> MakeWriter<'a> + Send + Sync + 'static,
{
    tracing_subscriber::fmt()
        .with_env_filter(filter(spec))
        .with_writer(writer)
        .finish()
}

/// Installs the subscriber for the whole process (once; a second call does nothing).
pub fn init() {
    let _ = tracing::subscriber::set_global_default(subscriber(
        std::env::var("RUST_LOG").ok().as_deref(),
        std::io::stderr,
    ));
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    fn output(spec: Option<&str>) -> String {
        let sink = Arc::new(Mutex::new(Vec::new()));
        let writer = sink.clone();
        let subscriber = subscriber(spec, move || Sink(writer.clone()));
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!("info line");
            tracing::debug!("debug line");
        });
        String::from_utf8(sink.lock().unwrap().clone()).unwrap()
    }

    struct Sink(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for Sink {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn by_default_info_lines_are_written_and_debug_lines_are_not() {
        let out = output(None);
        assert!(out.contains("info line"), "{out}");
        assert!(!out.contains("debug line"), "{out}");
    }

    #[test]
    fn rust_log_can_turn_debug_on_and_a_filter_that_cannot_be_read_means_info() {
        assert!(output(Some("debug")).contains("debug line"));
        let out = output(Some("=== not a filter ==="));
        assert!(
            out.contains("info line") && !out.contains("debug line"),
            "{out}"
        );
    }

    /// The log statements of a source text: `tracing::warn!(..)` and a bare `warn!(..)` (after a
    /// `use tracing::warn`), each up to its closing parenthesis, over any number of lines.
    fn log_statements(text: &str) -> Vec<&str> {
        let mut found = Vec::new();
        for level in ["error", "warn", "info", "debug", "trace"] {
            let opener = format!("{level}!(");
            for (at, _) in text.match_indices(&opener) {
                let before = text[..at].chars().next_back();
                if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                    continue; // another macro, e.g. `my_warn!(`
                }
                let start = if text[..at].ends_with("tracing::") {
                    at - "tracing::".len()
                } else {
                    at
                };
                if text[..at].ends_with("::") && start == at {
                    continue; // another path, e.g. `log::warn!(`
                }
                let mut depth = 0usize;
                let mut end = text.len();
                let (mut in_string, mut escaped) = (false, false);
                for (i, c) in text[at..].char_indices() {
                    if in_string {
                        match c {
                            _ if escaped => escaped = false,
                            '\\' => escaped = true,
                            '"' => in_string = false,
                            _ => {}
                        }
                        continue;
                    }
                    match c {
                        '"' => in_string = true,
                        '(' => depth += 1,
                        ')' => {
                            depth -= 1;
                            if depth == 0 {
                                end = at + i + 1;
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                found.push(&text[start..end]);
            }
        }
        found
    }

    fn sources(dir: &std::path::Path, into: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                sources(&path, into);
            } else if path.extension().is_some_and(|e| e == "rs") {
                into.push(path);
            }
        }
    }

    #[test]
    fn a_parenthesis_inside_a_string_does_not_end_a_statement() {
        let found = log_statements(
            "warn!(\"smile :)\", token = 1);\nwarn!(\"open ( here\", a = 2);\nlet z = 1;",
        );
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found[0].contains("token = 1"), "{found:?}");
        assert!(found[1].ends_with("a = 2)"), "{found:?}");
    }

    #[test]
    fn the_scan_finds_qualified_bare_and_multiline_statements_and_skips_other_macros() {
        let text = "tracing::warn!(\"a\");\ninfo!(\"b {}\", f(x));\nlet y = format!(\"c\");\n\
                    debug!(\n    \"d\",\n    token = 1\n);\nmy_warn!(\"e\");\nlog::error!(\"f\");";
        let found = log_statements(text);
        assert_eq!(found.len(), 3, "{found:?}");
        assert!(found.contains(&"tracing::warn!(\"a\")"), "{found:?}");
        assert!(found.contains(&"info!(\"b {}\", f(x))"), "{found:?}");
        assert!(found.iter().any(|s| s.contains("token = 1")), "{found:?}");
    }

    /// Grep proof: no log statement of this crate names a field or a word that holds a token, an
    /// HA1, a secret or a password. (`%why` and `%error` values were read by hand: none carries one.)
    #[test]
    fn no_log_statement_mentions_a_token_an_ha1_a_secret_or_a_password() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        sources(&dir, &mut files);
        let mut seen = 0;
        for path in files.iter().filter(|p| !p.ends_with("logging.rs")) {
            let text = std::fs::read_to_string(path).unwrap();
            for statement in log_statements(&text) {
                seen += 1;
                let lower = statement.to_lowercase();
                for word in ["token", "ha1", "secret", "password"] {
                    assert!(!lower.contains(word), "{}: {statement}", path.display());
                }
            }
        }
        assert!(seen > 0, "the scan found no log statement at all");
    }
}
