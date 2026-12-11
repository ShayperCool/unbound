//! The GUI launches the same mobile build commands as the CLI. Each invocation owns its
//! output and staging directory so a build cannot overwrite the open editor's data.
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant, SystemTime},
};

#[derive(Default)]
pub struct Options {
    pub debug: bool,
    pub android: Android,
    pub ios: Ios,
}

#[derive(Default)]
pub struct Android {
    pub bundle: bool,
    pub gradle: bool,
    pub abi: usize,
    pub compression: usize,
    pub min_sdk: String,
    pub target_sdk: String,
    pub package: String,
}

#[derive(Default)]
pub struct Ios {
    pub simulator: bool,
    pub archive: bool,
    pub export_only: bool,
    pub bundle_id: String,
    pub deployment: String,
    pub team: String,
}

pub const ABI: [&str; 3] = ["arm64-v8a", "x86_64", "armeabi-v7a"];
pub const COMPRESSION: [&str; 3] = ["etc2", "astc", "none"];

fn sdk(s: &str) -> Result<Option<u32>> {
    if s.trim().is_empty() {
        return Ok(None);
    }
    let level = s
        .trim()
        .parse::<u32>()
        .context("SDK level must be a positive integer")?;
    ensure!(level > 0, "SDK level must be positive");
    Ok(Some(level))
}

impl Options {
    fn command(
        &self,
        exe: &Path,
        platform: &str,
        project: &Path,
        dir: &Path,
    ) -> Result<(Command, PathBuf)> {
        let mut cmd = Command::new(exe);
        cmd.arg("build");
        let output = match platform {
            "Android" => {
                let a = &self.android;
                let min = sdk(&a.min_sdk)?;
                let target = sdk(&a.target_sdk)?;
                if let (Some(min), Some(target)) = (min, target) {
                    ensure!(min <= target, "Minimum SDK exceeds target SDK");
                }
                cmd.args([
                    "android",
                    "--abi",
                    ABI[a.abi],
                    "--texture-compression",
                    COMPRESSION[a.compression],
                ]);
                if a.bundle {
                    cmd.arg("--aab");
                }
                if a.gradle {
                    cmd.arg("--gradle");
                }
                if let Some(v) = min {
                    cmd.arg("--min-sdk").arg(v.to_string());
                }
                if let Some(v) = target {
                    cmd.arg("--target-sdk").arg(v.to_string());
                }
                if !a.package.trim().is_empty() {
                    cmd.arg("--package-name").arg(a.package.trim());
                }
                dir.join(if a.bundle { "Player.aab" } else { "Player.apk" })
            }
            "iOS" => {
                let i = &self.ios;
                cmd.args([
                    "ios",
                    if i.simulator {
                        "--simulator"
                    } else {
                        "--device"
                    },
                ]);
                let archive = i.archive && !i.simulator && !i.export_only;
                if archive {
                    cmd.arg("--ipa");
                }
                if i.export_only {
                    cmd.arg("--no-xcodebuild");
                }
                for (name, value) in [
                    ("--bundle-id", &i.bundle_id),
                    ("--deployment-target", &i.deployment),
                    ("--team-id", &i.team),
                ] {
                    if !value.trim().is_empty() {
                        cmd.arg(name).arg(value.trim());
                    }
                }
                dir.join(if archive { "Player.ipa" } else { "Xcode" })
            }
            _ => bail!("No player builder available for {platform}"),
        };
        cmd.arg(if self.debug { "--debug" } else { "--release" })
            .arg("--project")
            .arg(project)
            .arg("--out")
            .arg(&output)
            .arg("--project-data")
            .arg(dir.join("Data"));
        Ok((cmd, output))
    }
}

pub struct Job {
    pub platform: String,
    pub output: PathBuf,
    pub log: PathBuf,
    pub tail: String,
    pub started: Instant,
    pub elapsed: Duration,
    pub result: Option<Result<(), String>>,
    child: Child,
    last_read: Instant,
}

impl Job {
    pub fn launch(project: &Path, platform: &str, options: &Options) -> Result<Self> {
        ensure!(
            project.is_absolute() && project.join("Assets").is_dir(),
            "Open a project before building"
        );
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)?
            .as_millis();
        let dir = unbound_project::unbound_dir(project)
            .join("Builds")
            .join(format!("{platform}-{stamp}"));
        let (mut cmd, output) =
            options.command(&std::env::current_exe()?, platform, project, &dir)?;
        ensure!(
            platform != "iOS" || cfg!(target_os = "macos"),
            "iOS builds require macOS and Xcode"
        );
        fs::create_dir_all(dir.parent().unwrap())?;
        fs::create_dir(&dir)?;
        let log = dir.join("build.log");
        let file = File::create(&log)?;
        let child = cmd
            .stdin(Stdio::null())
            .stdout(file.try_clone()?)
            .stderr(file)
            .spawn()
            .context("Starting the build process")?;
        let started = Instant::now();
        Ok(Self {
            platform: platform.into(),
            output,
            log,
            tail: String::new(),
            started,
            elapsed: Duration::ZERO,
            result: None,
            child,
            last_read: started,
        })
    }

    pub fn update(&mut self) -> bool {
        if self.result.is_some() || self.last_read.elapsed() < Duration::from_millis(350) {
            return false;
        }
        self.last_read = Instant::now();
        self.elapsed = self.started.elapsed();
        self.result = match self.child.try_wait() {
            Ok(None) => None,
            Ok(Some(code)) if !code.success() => Some(Err(format!("Build failed ({code})"))),
            Ok(Some(_)) if !self.output.exists() => {
                Some(Err("Build finished without producing its output".into()))
            }
            Ok(Some(_)) => Some(Ok(())),
            Err(e) => Some(Err(e.to_string())),
        };
        if let Ok(mut f) = File::open(&self.log) {
            let mut bytes = Vec::new();
            if f.seek(SeekFrom::End(-8192)).is_err() {
                let _ = f.rewind();
            }
            if f.take(16384).read_to_end(&mut bytes).is_ok() {
                self.tail = String::from_utf8_lossy(&bytes).into_owned();
            }
        }
        self.result.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mobile_commands_are_isolated_and_use_explicit_targets() {
        let mut o = Options::default();
        let command = |o: &Options, p| {
            o.command(
                Path::new("unbound"),
                p,
                Path::new("/a project"),
                Path::new("/out"),
            )
        };
        assert!(command(&o, "Windows").is_err());
        o.android.min_sdk = "30".into();
        o.android.target_sdk = "29".into();
        assert!(command(&o, "Android").is_err());
        o.android.target_sdk = "34".into();
        o.android.bundle = true;
        o.android.abi = 1;
        let (cmd, path) = command(&o, "Android").unwrap();
        assert!(path.ends_with("Player.aab"));
        assert_eq!(
            cmd.get_args().collect::<Vec<_>>(),
            [
                "build",
                "android",
                "--abi",
                "x86_64",
                "--texture-compression",
                "etc2",
                "--aab",
                "--min-sdk",
                "30",
                "--target-sdk",
                "34",
                "--release",
                "--project",
                "/a project",
                "--out",
                "/out/Player.aab",
                "--project-data",
                "/out/Data"
            ]
        );
        o.ios.archive = true;
        o.ios.simulator = true;
        let (cmd, path) = command(&o, "iOS").unwrap();
        assert!(path.ends_with("Xcode"));
        assert!(cmd.get_args().any(|a| a == "--simulator"));
        assert!(
            !cmd.get_args()
                .any(|a| a == "--ipa" || a == "--aab" || a == "--min-sdk")
        );
    }
}
