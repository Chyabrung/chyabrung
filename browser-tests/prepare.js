// Runs before the tests: builds the app they open, checks its views and compiles its Rust scripts.
import { execSync } from "node:child_process";
import { copyFileSync, mkdirSync } from "node:fs";

const app = new URL("./app/", import.meta.url);
const run = (command) => execSync(command, { cwd: app, stdio: "inherit" });

mkdirSync(new URL("views/components/", app), { recursive: true });
copyFileSync(new URL("../crates/cli/assets/ui.chy.rs", import.meta.url), new URL("views/components/ui.chy.rs", app));
run("cargo run --quiet -p chyabrung-cli -- check");
