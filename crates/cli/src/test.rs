//! `chy test`: run the app's tests, optionally measuring how much code they cover.

use crate::util::{step, which, CliResult};
use std::process::Command;

/// What `chy test` was asked to do.
pub struct TestOptions {
    pub filter: Option<String>,
    pub coverage: bool,
    pub update_snapshots: bool,
    pub release: bool,
    pub features: Option<String>,
    pub args: Vec<String>,
}

/// The cargo arguments for these options.
fn cargo_args(o: &TestOptions) -> Vec<String> {
    let mut args = vec![if o.coverage { "llvm-cov" } else { "test" }.to_string()];
    if o.release {
        args.push("--release".into());
    }
    if let Some(f) = &o.features {
        args.extend(["--features".into(), f.clone()]);
    }
    args.extend(o.filter.clone());
    if !o.args.is_empty() {
        args.push("--".into());
        args.extend(o.args.iter().cloned());
    }
    args
}

/// `chy test`
pub fn run(o: TestOptions) -> CliResult {
    crate::util::package_name()?;
    if o.coverage && !which("cargo-llvm-cov") {
        return Err("coverage needs cargo-llvm-cov. Install it once, then run `chy test --coverage` again:\n\n    \
                    rustup component add llvm-tools\n    cargo install cargo-llvm-cov"
            .into());
    }
    step(if o.coverage { "running the tests and measuring coverage" } else { "running the tests" });
    let mut command = Command::new("cargo");
    if o.update_snapshots {
        command.env("CHY_UPDATE_SNAPSHOTS", "1");
    }
    let status = command.args(cargo_args(&o)).status().map_err(|e| format!("failed to run cargo: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err("the tests did not pass (see the messages above)".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_the_cargo_command() {
        let mut o = TestOptions { filter: None, coverage: false, update_snapshots: false, release: false, features: None, args: vec![] };
        assert_eq!(cargo_args(&o), ["test"]);
        o.filter = Some("posts".into());
        o.features = Some("extra".into());
        o.args = vec!["--nocapture".into()];
        assert_eq!(cargo_args(&o), ["test", "--features", "extra", "posts", "--", "--nocapture"]);
        o.release = true;
        assert_eq!(cargo_args(&o)[..2], ["test", "--release"]);
        o.coverage = true;
        assert_eq!(cargo_args(&o)[0], "llvm-cov");
    }
}
