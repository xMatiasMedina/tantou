//! Installing an agent: with the user's Node.js and its npm, into
//! `agents/<provider>/pkg` in 短刀's data folder. Its login and settings go
//! to `agents/<provider>/home`.

use super::catalog::Provider;
use crate::error::AppError;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::process::Command;

/// Where a provider's agent lives.
#[derive(Debug, Clone)]
pub struct AgentDirs {
    pub package: PathBuf,
    pub home: PathBuf,
    /// The agent's working folder: empty, so there is nothing to wander into.
    pub work: PathBuf,
}

impl AgentDirs {
    pub fn new(base: &Path, provider: Provider) -> Self {
        let root = base.join(provider.id());
        Self {
            package: root.join("pkg"),
            home: root.join("home"),
            work: base.join("work"),
        }
    }
}

/// `node.exe` on PATH or in its usual install folder.
pub fn find_node() -> Option<PathBuf> {
    let on_path = std::env::var_os("PATH")
        .map(|path| {
            std::env::split_paths(&path)
                .map(|dir| dir.join("node.exe"))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let usual = ["ProgramFiles", "ProgramW6432"]
        .iter()
        .filter_map(std::env::var_os)
        .map(|dir| PathBuf::from(dir).join("nodejs").join("node.exe"));
    on_path.into_iter().chain(usual).find(|path| path.is_file())
}

/// The script npm runs from, next to `node.exe`.
fn npm_cli(node: &Path) -> Option<PathBuf> {
    let cli = node
        .parent()?
        .join("node_modules")
        .join("npm")
        .join("bin")
        .join("npm-cli.js");
    cli.is_file().then_some(cli)
}

/// The installed agent's start script, from its package's `bin`.
pub fn entry(dirs: &AgentDirs, provider: Provider) -> Option<PathBuf> {
    let root = dirs.package.join("node_modules").join(provider.package());
    let manifest: Value =
        serde_json::from_slice(&std::fs::read(root.join("package.json")).ok()?).ok()?;
    let bin = match manifest.get("bin")? {
        Value::String(path) => path.clone(),
        Value::Object(map) => map.values().next()?.as_str()?.to_owned(),
        _ => return None,
    };
    let script = root.join(bin);
    script.is_file().then_some(script)
}

/// True when the agent and its Windows program are both there.
pub fn is_installed(dirs: &AgentDirs, provider: Provider) -> bool {
    entry(dirs, provider).is_some() && has_platform_package(dirs, provider)
}

fn has_platform_package(dirs: &AgentDirs, provider: Provider) -> bool {
    provider.platform_package().is_none_or(|(_, name)| {
        dirs.package
            .join("node_modules")
            .join(name)
            .join("package.json")
            .is_file()
    })
}

/// A command that shows no console window.
pub fn hidden(program: &Path) -> Command {
    let mut command = Command::new(program);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    command.kill_on_drop(true);
    command
}

/// Ends `child` (and whatever it starts) when 短刀 ends, even if 短刀 is
/// killed: Windows doesn't stop child processes with their parent, so each
/// agent joins a job object that kills its processes when its last handle,
/// held by this process, closes.
#[cfg(windows)]
pub fn tie_to_app(child: &tokio::process::Child) {
    use std::sync::OnceLock;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };
    static JOB: OnceLock<usize> = OnceLock::new();
    let job = *JOB.get_or_init(|| {
        // SAFETY: plain Win32 calls on a handle this function owns; the info
        // struct outlives the call that reads it.
        unsafe {
            let Ok(job) = CreateJobObjectW(None, windows::core::PCWSTR::null()) else {
                return 0;
            };
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let size = u32::try_from(std::mem::size_of_val(&info)).unwrap_or(0);
            if SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                std::ptr::from_ref(&info).cast(),
                size,
            )
            .is_err()
            {
                return 0;
            }
            job.0 as usize
        }
    });
    if let (true, Some(process)) = (job != 0, child.raw_handle()) {
        // SAFETY: both handles are valid while `child` lives; the job keeps its own reference.
        unsafe {
            let _ = AssignProcessToJobObject(HANDLE(job as *mut _), HANDLE(process));
        }
    }
}

#[cfg(not(windows))]
pub fn tie_to_app(_child: &tokio::process::Child) {}

/// The version of the Windows program the installed agent expects.
fn platform_version(dirs: &AgentDirs, parent: &str, platform: &str) -> Option<String> {
    let manifest: Value = serde_json::from_slice(
        &std::fs::read(
            dirs.package
                .join("node_modules")
                .join(parent)
                .join("package.json"),
        )
        .ok()?,
    )
    .ok()?;
    manifest["optionalDependencies"][platform]
        .as_str()
        .map(str::to_owned)
}

/// Runs npm in the agent's folder, adding its output to `install.log` there.
async fn npm(node: &Path, cli: &Path, dirs: &AgentDirs, args: &[&str]) -> Result<(), String> {
    let output = hidden(node)
        .arg(cli)
        .args(args)
        .current_dir(&dirs.package)
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|e| format!("Couldn't run npm: {e}"))?;
    let log = format!(
        "> npm {}\n{}{}\n",
        args.join(" "),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let _ = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dirs.package.join("install.log"))
        .and_then(|mut file| std::io::Write::write_all(&mut file, log.as_bytes()));
    if output.status.success() {
        return Ok(());
    }
    let message = String::from_utf8_lossy(&output.stderr);
    let lines: Vec<&str> = message.lines().filter(|l| !l.trim().is_empty()).collect();
    Err(lines[lines.len().saturating_sub(3)..].join(" "))
}

/// Installs (or updates) the provider's agent, then its Windows program by
/// name when npm dropped that optional download.
pub async fn install(node: &Path, dirs: &AgentDirs, provider: Provider) -> Result<(), AppError> {
    let cli = npm_cli(node).ok_or_else(|| {
        AppError::Ai(format!(
            "短刀 found Node.js but not npm next to it ({}). Reinstall Node.js from nodejs.org.",
            node.display()
        ))
    })?;
    let io = |source| AppError::Io {
        context: "Couldn't create the folder for the AI agent".into(),
        source,
    };
    std::fs::create_dir_all(&dirs.package).map_err(io)?;
    // A package.json of its own keeps npm from walking up and installing into
    // whatever project a parent folder holds.
    let manifest = dirs.package.join("package.json");
    if !manifest.is_file() {
        std::fs::write(&manifest, b"{\"private\": true}\n").map_err(io)?;
    }
    let failed = |detail: String| {
        AppError::Ai(format!(
            "Installing the {} app failed: {detail}",
            provider.name()
        ))
    };
    let spec = format!("{}@latest", provider.package());
    npm(
        node,
        &cli,
        dirs,
        &[
            "install",
            "--no-audit",
            "--no-fund",
            "--loglevel=error",
            &spec,
        ],
    )
    .await
    .map_err(failed)?;
    if let Some((parent, platform)) = provider
        .platform_package()
        .filter(|_| !is_installed(dirs, provider))
    {
        let version = platform_version(dirs, parent, platform).unwrap_or_else(|| "latest".into());
        let spec = format!("{platform}@{version}");
        npm(
            node,
            &cli,
            dirs,
            &[
                "install",
                "--no-save",
                "--no-audit",
                "--no-fund",
                "--loglevel=error",
                &spec,
            ],
        )
        .await
        .map_err(failed)?;
    }
    if is_installed(dirs, provider) {
        Ok(())
    } else {
        Err(AppError::Ai(format!(
            "The {} app downloaded only in part. Check the internet connection and sign in again.",
            provider.name()
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entry_should_follow_the_package_bin() {
        let dir = tempfile::tempdir().expect("temp");
        let dirs = AgentDirs::new(dir.path(), Provider::Gemini);
        let root = dirs
            .package
            .join("node_modules")
            .join("@google")
            .join("gemini-cli");
        std::fs::create_dir_all(root.join("bundle")).expect("mkdir");
        std::fs::write(
            root.join("package.json"),
            r#"{"bin": {"gemini": "bundle/gemini.js"}}"#,
        )
        .expect("write");
        assert_eq!(entry(&dirs, Provider::Gemini), None, "no script yet");
        std::fs::write(root.join("bundle").join("gemini.js"), "").expect("write");
        assert_eq!(
            entry(&dirs, Provider::Gemini),
            Some(root.join("bundle").join("gemini.js"))
        );
    }

    #[test]
    fn is_installed_should_need_the_windows_program_package() {
        let dir = tempfile::tempdir().expect("temp");
        let dirs = AgentDirs::new(dir.path(), Provider::Grok);
        let root = dirs
            .package
            .join("node_modules")
            .join("@xai-official")
            .join("grok");
        std::fs::create_dir_all(root.join("bin")).expect("mkdir");
        std::fs::write(
            root.join("package.json"),
            r#"{"bin": {"grok": "bin/grok"}}"#,
        )
        .expect("write");
        std::fs::write(root.join("bin").join("grok"), "").expect("write");
        let before = is_installed(&dirs, Provider::Grok);
        let platform = dirs
            .package
            .join("node_modules")
            .join("@xai-official")
            .join("grok-win32-x64");
        std::fs::create_dir_all(&platform).expect("mkdir");
        std::fs::write(platform.join("package.json"), "{}").expect("write");
        assert_eq!((before, is_installed(&dirs, Provider::Grok)), (false, true));
    }
}
