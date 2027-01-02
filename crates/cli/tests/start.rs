//! The program itself, started like a user does.

#[test]
fn starts_and_explains() {
    let dir = tempfile::tempdir().unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_chy")).args(["make:plugin", "Reports"]).current_dir(dir.path()).output().unwrap();
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.code() == Some(1) && text.contains("inside a Chyabrung app"), "{:?} {text}", out.status);
}

#[test]
fn diagrams_are_a_program_of_their_own() {
    let dir = tempfile::tempdir().unwrap();
    let name = format!("chy{}", std::env::consts::EXE_SUFFIX);
    std::fs::copy(env!("CARGO_BIN_EXE_chy"), dir.path().join(&name)).unwrap();
    // Without the folders of PATH, where `chy-diagram` may be installed.
    let out = std::process::Command::new(dir.path().join(&name)).args(["diagram", "er", "--help"]).env("PATH", "").output().unwrap();
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.code() == Some(1) && text.contains("chy add diagram"), "{:?} {text}", out.status);
}
