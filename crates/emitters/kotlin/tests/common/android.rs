//! Runs the compiled programs on Android instead of a JVM: `VELD_ANDROID` is the serial number of a
//! device or emulator (`emulator-5554`), `VELD_ANDROID_SDK` the folder of the SDK.
//!
//! The classes become DEX files with `d8`, and `app_process` starts them: the runtime and the
//! network code of the device, without an app around it.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::Duration;

use veld_test_support::run_limited;

use super::kotlin::dir;
use super::repo_root;

const HOME: &str = "/data/local/tmp/veld";
const LIMIT: Duration = Duration::from_secs(300);

pub struct Android {
    adb: PathBuf,
    serial: String,
}

impl Android {
    /// The device of `VELD_ANDROID` with the programs of `jars` on it, or `None` without one.
    pub fn with(jars: &[&str]) -> Option<&'static Android> {
        static DEVICE: OnceLock<Option<Android>> = OnceLock::new();
        DEVICE
            .get_or_init(|| {
                let serial = std::env::var("VELD_ANDROID").ok()?;
                let sdk =
                    PathBuf::from(std::env::var_os("VELD_ANDROID_SDK").expect("VELD_ANDROID_SDK"));
                let device = Android {
                    adb: sdk.join("platform-tools").join(exe("adb")),
                    serial,
                };
                device.install(&sdk, jars);
                Some(device)
            })
            .as_ref()
    }

    fn install(&self, sdk: &Path, jars: &[&str]) {
        let dex = dir().join(".work/android");
        let _ = std::fs::remove_dir_all(&dex);
        std::fs::create_dir_all(&dex).unwrap();
        // `d8` is a script around this class; the script of Windows cannot take many arguments.
        let tools = newest(&sdk.join("build-tools")).join("lib/d8.jar");
        let mut d8 = Command::new("java");
        d8.args(["-Xmx1500m", "-cp"])
            .arg(tools)
            .args(["com.android.tools.r8.D8", "--min-api", "26", "--lib"])
            .arg(newest(&sdk.join("platforms")).join("android.jar"))
            .arg("--output")
            .arg(dex.join("programs.jar"))
            .args(jars);
        ok(&mut d8, "d8");
        self.shell(&format!("rm -rf {HOME} && mkdir -p {HOME}"));
        self.push(&dex.join("programs.jar"), "programs.jar");
        self.push(&repo_root().join("tests/wire"), "wire");
    }

    /// Runs the `main` of a class. A URL of this machine and a file of it are made to work there.
    pub fn run(&self, class: &str, args: &[&str]) -> String {
        let args: Vec<String> = args.iter().map(|a| self.argument(a)).collect();
        let command = format!(
            "CLASSPATH={HOME}/programs.jar app_process -Xmx256m {HOME} veldtest.OnAndroid {class} {}",
            args.join(" ")
        );
        std::panic::catch_unwind(|| self.shell(&command)).unwrap_or_else(|_| {
            // Android kills a program that throws and says why in its log only.
            let log = self.shell("logcat -d -t 60 -s AndroidRuntime:E");
            panic!("{class} failed on {}\n{log}", self.serial)
        })
    }

    fn argument(&self, arg: &str) -> String {
        if let Some(port) = arg.strip_prefix("http://127.0.0.1:") {
            let port = format!("tcp:{port}");
            ok(self.adb().args(["reverse", &port, &port]), "adb reverse");
        } else if Path::new(arg) == repo_root().join("tests/wire") {
            return format!("{HOME}/wire");
        } else if Path::new(arg).is_file() {
            let name = Path::new(arg).file_name().unwrap().to_string_lossy();
            self.push(Path::new(arg), &name);
            return format!("{HOME}/{name}");
        }
        arg.to_string()
    }

    fn push(&self, from: &Path, name: &str) {
        let to = format!("{HOME}/{name}");
        ok(self.adb().arg("push").arg(from).arg(to), "adb push");
    }

    fn shell(&self, command: &str) -> String {
        ok(self.adb().args(["shell", command]), command)
    }

    fn adb(&self) -> Command {
        let mut adb = Command::new(&self.adb);
        adb.args(["-s", &self.serial]);
        adb
    }
}

fn exe(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

/// The folder with the highest version in its name.
fn newest(dir: &Path) -> PathBuf {
    let version = |path: &PathBuf| -> Vec<u32> {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        name.split(|c: char| !c.is_ascii_digit())
            .filter_map(|part| part.parse().ok())
            .collect()
    };
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .max_by_key(version)
        .unwrap()
}

fn ok(command: &mut Command, what: &str) -> String {
    let out = run_limited(command, LIMIT).unwrap_or_else(|e| panic!("{what}: {e}"));
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "{what} failed\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    stdout
}
