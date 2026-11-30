use std::{path::Path, process::Command};

/// Build and exercise the exact linux/amd64 image that will be published for Vercel.
pub(crate) fn run(root: &Path) -> Result<(), String> {
    let git = |args: &[&str]| output(Command::new("git").args(args).current_dir(root));
    let mut args = std::env::args().skip(2);
    let requested = args.next().filter(|rev| !rev.is_empty());
    if args.next().is_some() {
        return Err("usage: cargo xtask registry-image [commit]".into());
    }
    if requested.is_none() && !git(&["status", "--porcelain"])?.is_empty() {
        return Err("commit the registry source before creating a production image".into());
    }
    let revision = format!("{}^{{commit}}", requested.as_deref().unwrap_or("HEAD"));
    let commit = git(&["rev-parse", "--verify", "--end-of-options", &revision])?;
    let temp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let tree = temp.path().join("source");
    std::fs::create_dir(&tree).map_err(|e| e.to_string())?;
    let archive = temp.path().join("source.tar");
    let file = std::fs::File::create(&archive).map_err(|e| e.to_string())?;
    let status = Command::new("git")
        .current_dir(root)
        .args(["archive", "--format=tar", &commit])
        .stdout(file)
        .status()
        .map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(format!("archive registry revision: {status}"));
    }
    let status = Command::new("tar")
        .arg("-xf")
        .arg(&archive)
        .arg("-C")
        .arg(&tree)
        .status()
        .map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(format!("extract registry revision: {status}"));
    }
    let image = format!("ghcr.io/amxv/denju-server:git-{commit}");
    let status = Command::new("docker")
        .current_dir(&tree)
        .args([
            "build",
            "--platform",
            "linux/amd64",
            "-f",
            "Dockerfile.vercel",
            "--label",
        ])
        .arg(format!("org.opencontainers.image.revision={commit}"))
        .args(["-t", &image, "."])
        .status()
        .map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(format!("registry image build failed: {status}"));
    }
    let smoke = std::env::current_exe().map_err(|e| e.to_string())?;
    let status = Command::new(smoke)
        .current_dir(root)
        .args(["self-host-smoke", "--image", &image])
        .status()
        .map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(format!("registry image smoke failed: {status}"));
    }
    let status = Command::new("docker")
        .args(["push", &image])
        .status()
        .map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(format!("GHCR push failed: {status}"));
    }
    let refs = output(Command::new("docker").args([
        "image",
        "inspect",
        "--format",
        "{{range .RepoDigests}}{{println .}}{{end}}",
        &image,
    ]))?;
    let digest = refs
        .lines()
        .find_map(|s| s.strip_prefix("ghcr.io/amxv/denju-server@"))
        .ok_or_else(|| "published image has no registry digest".to_owned())?;
    println!("gh workflow run registry-deploy.yml --ref main -f digest={digest}");
    Ok(())
}

fn output(command: &mut Command) -> Result<String, String> {
    let result = command.output().map_err(|e| e.to_string())?;
    if !result.status.success() {
        return Err(format!("{command:?} failed with {}", result.status));
    }
    Ok(String::from_utf8_lossy(&result.stdout).trim().to_owned())
}
