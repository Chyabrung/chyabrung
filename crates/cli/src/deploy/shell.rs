//! Running other programs, or only showing them with `--dry-run`.

use crate::util::CliResult;
use std::cell::RefCell;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// A command to run.
#[derive(Debug, Clone, Default)]
pub struct Cmd {
    program: String,
    args: Vec<String>,
    env: Vec<(String, String)>,
    stdin: Option<String>,
}

impl Cmd {
    pub fn new(program: &str) -> Self {
        // On Windows `npx` is a script, which needs its extension.
        let program = if cfg!(windows) && program == "npx" { "npx.cmd" } else { program };
        Self { program: program.into(), ..Self::default() }
    }

    pub fn arg(mut self, a: impl Into<String>) -> Self {
        self.args.push(a.into());
        self
    }

    pub fn args<S: Into<String>>(mut self, args: impl IntoIterator<Item = S>) -> Self {
        self.args.extend(args.into_iter().map(Into::into));
        self
    }

    pub fn env(mut self, k: &str, v: impl Into<String>) -> Self {
        self.env.push((k.into(), v.into()));
        self
    }

    pub fn stdin(mut self, text: impl Into<String>) -> Self {
        self.stdin = Some(text.into());
        self
    }

    /// The command line, without `env` and `stdin` (they may hold secrets).
    pub fn shown(&self) -> String {
        std::iter::once(&self.program)
            .chain(&self.args)
            .map(|a| if a.is_empty() || a.contains([' ', '"', '{', '\n', '$']) { format!("'{a}'") } else { a.clone() })
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn command(&self) -> Command {
        let mut c = Command::new(&self.program);
        c.args(&self.args).envs(self.env.iter().map(|(k, v)| (k, v)));
        c.stdin(if self.stdin.is_some() { Stdio::piped() } else { Stdio::inherit() });
        c
    }

    fn spawn(&self, c: &mut Command) -> CliResult<std::process::Child> {
        let mut child = c.spawn().map_err(|e| format!("cannot run `{}`: {e}", self.program))?;
        if let (Some(text), Some(mut stdin)) = (&self.stdin, child.stdin.take()) {
            // A program that exits early closes the pipe; its status tells why.
            let _ = stdin.write_all(text.as_bytes());
        }
        Ok(child)
    }
}

/// Runs commands. With `dry`, prints them instead.
#[derive(Default)]
pub struct Shell {
    pub dry: bool,
    shown: RefCell<Vec<String>>,
}

impl Shell {
    pub fn new(dry: bool) -> Self {
        Self { dry, ..Self::default() }
    }

    fn show(&self, cmd: &Cmd) {
        let line = cmd.shown();
        println!("  $ {line}");
        self.shown.borrow_mut().push(line);
    }

    /// Run a command, showing its output.
    pub fn run(&self, cmd: &Cmd) -> CliResult {
        if self.dry {
            self.show(cmd);
            return Ok(());
        }
        let status = cmd.spawn(&mut cmd.command())?.wait().map_err(|e| e.to_string())?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("`{}` failed ({status})", cmd.shown()))
        }
    }

    /// Run a command and return what it prints. A dry run returns `example`.
    pub fn read(&self, cmd: &Cmd, example: &str) -> CliResult<String> {
        if self.dry {
            self.show(cmd);
            return Ok(example.into());
        }
        let mut c = cmd.command();
        c.stdout(Stdio::piped()).stderr(Stdio::piped());
        let out = cmd.spawn(&mut c)?.wait_with_output().map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
        } else {
            Err(format!("`{}` failed: {}", cmd.shown(), String::from_utf8_lossy(&out.stderr).trim()))
        }
    }

    /// Wait, except in a dry run.
    pub fn sleep(&self, seconds: u64) {
        if !self.dry {
            std::thread::sleep(std::time::Duration::from_secs(seconds));
        }
    }

    /// Fail unless `program` is installed. A dry run needs no tools.
    pub fn needs(&self, program: &str, hint: &str) -> CliResult {
        if self.dry || crate::util::which(program) {
            Ok(())
        } else {
            Err(format!("`{program}` is not installed: {hint}"))
        }
    }

    /// The commands a dry run has shown.
    #[cfg(test)]
    pub fn shown(&self) -> String {
        self.shown.borrow().join("\n")
    }
}

/// A file with secrets, readable by this user only and deleted when dropped.
pub struct SecretFile(PathBuf);

/// Create a file that only its owner can read.
pub fn create_private(path: &Path, content: &str) -> CliResult {
    let mut open = std::fs::OpenOptions::new();
    open.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    open.open(path)
        .and_then(|mut f| f.write_all(content.as_bytes()))
        .map_err(|e| format!("cannot write {}: {e}", path.display()))
}

impl SecretFile {
    /// Written to `target/deploy/`. A dry run writes nothing.
    pub fn new(sh: &Shell, name: &str, content: &str) -> CliResult<Self> {
        let file = Self(Path::new("target/deploy").join(name));
        if sh.dry {
            return Ok(file);
        }
        std::fs::create_dir_all("target/deploy").map_err(|e| e.to_string())?;
        let _ = std::fs::remove_file(&file.0);
        create_private(&file.0, content)?;
        Ok(file)
    }

    /// Path with forward slashes.
    pub fn path(&self) -> String {
        self.0.to_string_lossy().replace('\\', "/")
    }

    /// Absolute path, for tools that resolve paths from elsewhere.
    pub fn absolute(&self) -> String {
        std::path::absolute(&self.0).unwrap_or_else(|_| self.0.clone()).to_string_lossy().replace('\\', "/")
    }
}

impl Drop for SecretFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
