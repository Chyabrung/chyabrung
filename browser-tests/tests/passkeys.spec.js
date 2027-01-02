import { expect, mark, stayed, test } from "./app.js";

// Browsers do not make passkeys for an IP address.
const site = (port) => `http://localhost:${port}`;
test.use({ baseURL: site(2117) });

/** A fingerprint reader made of software. Only Chrome has one. */
async function reader(page) {
  const chrome = await page.context().newCDPSession(page);
  await chrome.send("WebAuthn.enable");
  const { authenticatorId } = await chrome.send("WebAuthn.addVirtualAuthenticator", {
    options: { protocol: "ctap2", transport: "internal", hasResidentKey: true, hasUserVerification: true, isUserVerified: true },
  });
  return { finger: (right) => chrome.send("WebAuthn.setUserVerified", { authenticatorId, isUserVerified: right }) };
}

test("adds a passkey, logs in with it and removes it", async ({ page, room, browserName }) => {
  test.skip(browserName !== "chromium", "needs the virtual authenticator of Chrome");
  const { finger } = await reader(page);
  await page.goto(`${room}/enter`);
  await expect(page.locator("text=No passkeys yet.")).toBeVisible();
  await mark(page);
  await page.fill("[name=name]", "My laptop");
  await page.click("text=Add a passkey");
  await expect(page.locator("li strong")).toHaveText("My laptop");
  await expect(page.locator("#chy-toasts")).toContainText("Passkey added");
  expect(await stayed(page)).toBe(true);

  await page.fill("[name=name]", "Again");
  await page.click("text=Add a passkey");
  await expect(page.locator("#chy-toasts")).toContainText("already has a passkey");

  await page.goto("/who");
  await page.goto("/who");
  await expect(page.locator("body")).toHaveText("nobody");
  await page.goto("/passkey");
  await finger(false);
  await page.click("text=Log in with a passkey");
  await expect(page.locator("#chy-toasts")).toContainText("No passkey was used");
  await finger(true);
  await page.click("text=Log in with a passkey");
  await page.waitForURL((url) => url.pathname === "/");
  await page.goto("/settings/passkeys");
  await expect(page.locator("li")).toContainText("Last used");

  page.on("dialog", (d) => d.accept());
  await page.click("text=Remove");
  await expect(page.locator("text=No passkeys yet.")).toBeVisible();
  await page.goto("/passkey");
  await page.click("text=Log in with a passkey");
  await expect(page.locator("p.text-red-700")).toContainText("not known here");
  await page.goto("/who");
  await expect(page.locator("body")).toHaveText(room.slice(1));
});

test("says why an address cannot have passkeys", async ({ page }) => {
  await page.goto("http://127.0.0.1:2117/passkey");
  await page.click("text=Log in with a passkey");
  await expect(page.locator("#chy-toasts")).toContainText(/Open http:\/\/localhost:2117|need a newer browser/);
});

test("a form with a passkey asks for confirmation once", async ({ page, browserName }) => {
  test.skip(browserName !== "chromium", "needs the virtual authenticator of Chrome");
  await reader(page);
  await page.goto("/enter-once/enter");
  await page.evaluate(() => document.querySelector("form").setAttribute("chy:confirm", "Sure?"));
  let asked = 0;
  page.on("dialog", (d) => (asked++, d.accept()));
  await page.fill("[name=name]", "My laptop");
  await page.click("text=Add a passkey");
  await expect(page.locator("li strong")).toHaveText("My laptop");
  expect(asked).toBe(1);
});
