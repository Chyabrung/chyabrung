//! The compile errors `#[model]` gives for common mistakes. Each file in
//! `tests/compile_errors/` must fail with the message in its `.stderr` file
//! (regenerate them with `TRYBUILD=overwrite cargo test --features full --test compile_errors`).

#[test]
fn model_mistakes_explain_themselves() {
    trybuild::TestCases::new().compile_fail("tests/compile_errors/*.rs");
}
