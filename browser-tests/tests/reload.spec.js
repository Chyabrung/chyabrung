// What `chy dev` does after a change, with the app started the way it does.
import { expect, mark, stayed, test } from "./app.js";

test.use({ baseURL: "http://127.0.0.1:2118" });

test("a change shows without losing what was typed and opened", async ({ page, room }) => {
  await page.goto(`${room}/hot`);
  // The connection for changes opens after the page.
  await page.waitForTimeout(500);
  await mark(page);
  await page.fill("#typed", "half a word");
  await page.click("text=Open");
  await page.request.get(`${room}/change`);
  await expect(page.locator("#version")).toHaveText("Version 2");
  await expect(page.locator("#dialog p")).toHaveText("In the dialog 2");
  await expect(page.locator("#dialog")).toBeVisible();
  await expect(page.locator("#typed")).toHaveValue("half a word");
  expect(await stayed(page)).toBe(true);

  // A new script needs a real reload, which keeps them too.
  await page.request.get(`${room}/change`);
  await expect(page.locator("#version")).toHaveText("Version 3");
  await expect.poll(() => page.evaluate(() => window.newScript)).toBe(true);
  expect(await stayed(page)).toBe(false);
  await expect(page.locator("#typed")).toHaveValue("half a word");
  await expect(page.locator("#dialog")).toBeVisible();
});
