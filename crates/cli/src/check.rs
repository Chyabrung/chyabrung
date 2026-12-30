//! `chy check`: build the app, let it look over its own views (see
//! `chyabrung_core::check`) and compile the Rust scripts in them.

use crate::util::{ok, step, CliResult};
use chyabrung_core::check::{Report, CHECK_MARKER};

/// `chy check`
pub fn run(features: Option<&str>, json: bool) -> CliResult {
    crate::util::package_name()?;
    if !json {
        step("building the app to check its views");
    }
    let exe = crate::dev::cargo_build(crate::dev::Profile::Dev, features)?;
    let report: Report = crate::routes::ask(&exe, "check", "CHY_CHECK", CHECK_MARKER)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?);
    } else {
        print!("{}", text(&report));
        crate::react::build(false)?;
        crate::scripts::build(false)?;
    }
    match report.problems.len() {
        0 => {
            if !json {
                ok(&format!("{}, no problems", count(report.views, "view")));
            }
            Ok(())
        }
        n => Err(format!("{} found", count(n, "problem"))),
    }
}

fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

fn text(report: &Report) -> String {
    report.problems.iter().map(|p| format!("\x1b[1m{}:{}\x1b[0m: {}\n", p.file, p.line, p.message)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chyabrung_core::check::Problem;

    #[test]
    fn problems_are_places_an_editor_can_open() {
        let report = Report { views: 1, problems: vec![Problem { file: "views/home.chy.rs".into(), line: 3, message: "there is no filter `mony`".into() }] };
        assert_eq!(text(&report), "\x1b[1mviews/home.chy.rs:3\x1b[0m: there is no filter `mony`\n");
        assert_eq!(count(2, "problem"), "2 problems");
    }
}
