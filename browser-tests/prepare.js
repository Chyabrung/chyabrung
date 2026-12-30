// Runs before the tests: builds the app they open, checks its views and compiles its Rust scripts.
import { execSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync } from "node:fs";

const app = new URL("./app/", import.meta.url);
const run = (command) => execSync(command, { cwd: app, stdio: "inherit" });

mkdirSync(new URL("views/components/", app), { recursive: true });
copyFileSync(new URL("../crates/cli/assets/ui.chy.rs", import.meta.url), new URL("views/components/ui.chy.rs", app));
mkdirSync(new URL("views/passkeys/", app), { recursive: true });
for (const name of ["login", "settings"]) {
  copyFileSync(new URL(`../crates/cli/assets/passkeys/${name}.html`, import.meta.url), new URL(`views/passkeys/${name}.chy.rs`, app));
}
if (!existsSync(new URL("node_modules/", app))) run("npm ci");
run("cargo run --quiet -p chyabrung-cli -- check");
