//! The key files and configuration a customer puts into a checkout never reach a commit or a
//! build context; the example files stay tracked.

use std::{path::PathBuf, process::Command};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

const SECRETS: &[&str] = &[
    "docker/gateway/secrets/AuthKey_ABC123.p8",
    "docker/gateway/secrets/firebase-service-account.json",
    "docker/gateway/gateway.toml",
    "docker/gateway/push-sender.toml",
    "keys/AuthKey_ABC123.p8",
    "platforms/android/sample/google-services.json",
    "firebase-service-account.json",
];

const EXAMPLES: &[&str] = &[
    "docker/gateway/gateway.example.toml",
    "docker/gateway/push-sender.example.toml",
];

fn ignored(path: &str) -> bool {
    Command::new("git")
        .current_dir(root())
        .args(["check-ignore", "-q", "--no-index", path])
        .status()
        .expect("git runs")
        .success()
}

#[test]
fn git_ignores_every_secret_path_and_none_of_the_example_files() {
    let loose: Vec<_> = SECRETS.iter().filter(|p| !ignored(p)).collect();
    assert!(loose.is_empty(), "no .gitignore rule for {loose:?}");
    let hidden: Vec<_> = EXAMPLES.iter().filter(|p| ignored(p)).collect();
    assert!(hidden.is_empty(), "the examples are ignored: {hidden:?}");
}

#[test]
fn the_docker_build_context_leaves_out_every_secret_and_the_git_directory_but_not_the_examples() {
    let text = std::fs::read_to_string(root().join(".dockerignore")).expect("a .dockerignore");
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    for needed in [
        "docker/gateway/secrets",
        "docker/gateway/gateway.toml",
        "docker/gateway/push-sender.toml",
        "**/*.p8",
        "**/google-services.json",
        "**/firebase-service-account.json",
        ".git",
    ] {
        assert!(
            lines.contains(&needed),
            "{needed} is not in .dockerignore: {lines:?}"
        );
    }
    assert!(
        lines.iter().all(|l| !l.contains("example")),
        "an example file is excluded from the build context: {lines:?}"
    );
}
