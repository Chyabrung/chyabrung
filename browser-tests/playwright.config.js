import { defineConfig, devices } from "@playwright/test";

const port = 2117;
const devPort = 2118;

// The app twice: by itself, and as `chy dev` starts it.
const server = (port, env) => ({
  command: "cargo run --quiet -p browser-tests",
  cwd: "app",
  url: `http://127.0.0.1:${port}/health`,
  timeout: 300_000,
  env: { APP_ENV: "development", APP_PORT: String(port), ...env },
});

export default defineConfig({
  testDir: "tests",
  fullyParallel: true,
  forbidOnly: Boolean(process.env.CI),
  timeout: 20_000,
  reporter: "list",
  use: { baseURL: `http://127.0.0.1:${port}`, trace: "retain-on-failure" },
  projects: [
    { name: "chrome", use: { ...devices["Desktop Chrome"] } },
    { name: "firefox", use: { ...devices["Desktop Firefox"] } },
    { name: "safari", use: { ...devices["Desktop Safari"] } },
  ],
  webServer: [server(port), server(devPort, { CHY_LIVE_RELOAD: `http://127.0.0.1:${devPort}/reloads` })],
});
