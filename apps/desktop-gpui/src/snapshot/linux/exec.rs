//! Running helper executables with a deadline and an output cap (`execFile`), the seam tests
//! replace with scripted answers.

use crate::snapshot::runtime::{self, Latch};
use futures_lite::future::Boxed as BoxFuture;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Failure {
    pub stderr: String,
    pub code: Option<i32>,
    /// Killed at its deadline (`error.killed`).
    pub killed: bool,
    /// It could not start.
    pub missing: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub timeout: Duration,
    pub max_output: usize,
}

pub const HELPER: Limits = Limits {
    timeout: Duration::from_secs(20),
    max_output: 128 * 1024,
};

pub trait Exec: Send + Sync + 'static {
    fn run(
        &self,
        executable: PathBuf,
        args: Vec<String>,
        limits: Limits,
        cancel: Option<Latch<()>>,
    ) -> BoxFuture<Result<String, Failure>>;
}

pub type SharedExec = Arc<dyn Exec>;

pub struct System;

impl Exec for System {
    fn run(
        &self,
        executable: PathBuf,
        args: Vec<String>,
        limits: Limits,
        cancel: Option<Latch<()>>,
    ) -> BoxFuture<Result<String, Failure>> {
        Box::pin(async move {
            let child = async_process::Command::new(&executable)
                .args(&args)
                .stdin(async_process::Stdio::null())
                .stdout(async_process::Stdio::piped())
                .stderr(async_process::Stdio::piped())
                .kill_on_drop(true)
                .output();
            let cancelled = async move {
                match cancel {
                    Some(cancel) => cancel.wait().await,
                    None => std::future::pending::<()>().await,
                }
                Err(std::io::Error::other("cancelled"))
            };
            let output = runtime::timeout(limits.timeout, futures_lite::future::or(child, cancelled)).await;
            let Some(output) = output else {
                return Err(Failure {
                    killed: true,
                    ..Failure::default()
                });
            };
            let output = output.map_err(|error| Failure {
                missing: error.kind() == std::io::ErrorKind::NotFound,
                killed: error.to_string() == "cancelled",
                ..Failure::default()
            })?;
            let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
            let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
            if stdout.len() > limits.max_output || stderr.len() > limits.max_output {
                return Err(Failure {
                    stderr,
                    ..Failure::default()
                });
            }
            if output.status.success() {
                Ok(stdout)
            } else {
                Err(Failure {
                    stderr,
                    code: output.status.code(),
                    ..Failure::default()
                })
            }
        })
    }
}

pub fn system() -> SharedExec {
    Arc::new(System)
}

/// `lstat` that refuses links: the bytes of a regular file, or `None` when absent.
pub fn regular_file(path: &std::path::Path, refusal: &str) -> Result<Option<Vec<u8>>, String> {
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
        Ok(meta) if !meta.file_type().is_file() => Err(refusal.to_owned()),
        Ok(_) => std::fs::read(path).map(Some).map_err(|e| e.to_string()),
    }
}

/// A directory that must be a real directory when present.
pub fn regular_dir(path: &std::path::Path, refusal: &str) -> Result<bool, String> {
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.to_string()),
        Ok(meta) if !meta.file_type().is_dir() => Err(refusal.to_owned()),
        Ok(_) => Ok(true),
    }
}

/// Writes `bytes` to a staged file in `directory` and renames it over `target`.
pub fn install_file(target: &std::path::Path, bytes: &[u8], mode: u32) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let directory = target.parent().ok_or("Invalid helper path.")?;
    std::fs::create_dir_all(directory).map_err(|e| e.to_string())?;
    let staging = directory.join(format!(".install-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir(&staging).map_err(|e| e.to_string())?;
    let name = target.file_name().ok_or("Invalid helper path.")?;
    let staged = staging.join(name);
    let result = (|| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&staged)
            .map_err(|e| e.to_string())?;
        file.write_all(bytes).map_err(|e| e.to_string())?;
        drop(file);
        std::fs::rename(&staged, target).map_err(|e| e.to_string())
    })();
    let _ = std::fs::remove_dir_all(&staging);
    result
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::sync::Mutex;

    type Script = Box<dyn FnMut(&std::path::Path, &[String]) -> Result<String, Failure> + Send>;

    /// Answers each run from a script and records it.
    pub struct Scripted {
        pub calls: Mutex<Vec<(PathBuf, Vec<String>)>>,
        script: Mutex<Script>,
    }

    impl Scripted {
        pub fn new(
            script: impl FnMut(&std::path::Path, &[String]) -> Result<String, Failure> + Send + 'static,
        ) -> Arc<Scripted> {
            Arc::new(Scripted {
                calls: Mutex::default(),
                script: Mutex::new(Box::new(script)),
            })
        }

        pub fn set(
            &self,
            script: impl FnMut(&std::path::Path, &[String]) -> Result<String, Failure> + Send + 'static,
        ) {
            *self.script.lock().unwrap() = Box::new(script);
        }

        pub fn ran(&self, first: &str) -> Option<(PathBuf, Vec<String>)> {
            self.calls
                .lock()
                .unwrap()
                .iter()
                .find(|(_, args)| args.first().map(String::as_str) == Some(first))
                .cloned()
        }
    }

    impl Exec for Scripted {
        fn run(
            &self,
            executable: PathBuf,
            args: Vec<String>,
            _: Limits,
            _: Option<Latch<()>>,
        ) -> BoxFuture<Result<String, Failure>> {
            self.calls.lock().unwrap().push((executable.clone(), args.clone()));
            let result = (self.script.lock().unwrap())(&executable, &args);
            Box::pin(async move { result })
        }
    }

    pub fn failed(stderr: &str) -> Failure {
        Failure {
            stderr: stderr.into(),
            code: Some(1),
            ..Failure::default()
        }
    }
}
