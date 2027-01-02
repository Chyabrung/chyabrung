import { expect, mark, stayed, test } from "./app.js";

const rows = (page) => page.locator("#rows li");
const open = async (page, room) => {
  await page.goto(`${room}/board`);
  await expect(page.locator("#count")).toHaveText("0");
  await mark(page);
};

test("a button calls Rust and only what changed is replaced", async ({ page, room }) => {
  await open(page, room);
  await rows(page).first().locator(".note").fill("my note");
  await page.evaluate(() => (document.getElementById("mine").textContent = "script"));
  await page.click("#b");
  for (let i = 0; i < 5; i++) await page.click("#add");
  await expect(page.locator("#count")).toHaveText("10");
  await expect(page).toHaveTitle(/Board 10/);
  await expect(rows(page).first().locator(".note")).toHaveValue("my note");
  await expect(page.locator("#mine")).toHaveText("script");
  await expect(page.locator("#tab-b")).toBeVisible();
  await expect(page.locator("#tab-a")).toBeHidden();
  expect(await page.locator("#chy-live").count()).toBe(0);
  expect(await stayed(page)).toBe(true);
});

test("a form shows its messages, and keeps the row that has the focus", async ({ page, room }) => {
  await open(page, room);
  await page.click("#save");
  await expect(page.locator("#title-error")).toHaveText("Please enter a title");
  // The page refreshes itself every second, and the message stays.
  await page.waitForTimeout(2300);
  await expect(page.locator("#title-error")).toHaveText("Please enter a title");
  await page.fill("#title", "Eggs");
  await page.keyboard.press("Enter");
  await expect(rows(page)).toHaveCount(3);
  await expect(page.locator("#title")).toHaveValue("");
  await expect(page.locator("#title-error")).toHaveText("");
  expect(await stayed(page)).toBe(true);
});

test("a dialog closes when its form was right", async ({ page, room }) => {
  await open(page, room);
  await page.click("#open");
  await page.click("#dialog-save");
  await expect(page.locator("#title-error")).toHaveText("Please enter a title");
  await expect(page.locator("#dialog")).toBeVisible();
  await page.fill("#dialog-title", "Eggs");
  await page.click("#dialog-save");
  await expect(page.locator("#dialog")).toBeHidden();
  await expect(rows(page)).toHaveCount(3);
});

test("fields are sent while typing or with the next call", async ({ page, room }) => {
  await open(page, room);
  await page.locator("#search").pressSequentially("mil", { delay: 60 });
  await expect(rows(page)).toHaveCount(1);
  await page.keyboard.type("k");
  await expect(page.locator("#search")).toHaveValue("milk");
  await page.fill("#search", "");
  await expect(rows(page)).toHaveCount(2);
  await page.check("#done");
  await expect(page.locator("#is-done")).toHaveText("open");
  await page.click("#add");
  await expect(page.locator("#is-done")).toHaveText("done");
  await expect(page.locator("#done")).toBeChecked();
});

test("asks before removing", async ({ page, room }) => {
  await open(page, room);
  page.once("dialog", (d) => d.dismiss());
  await rows(page).first().locator("button").click();
  await expect(rows(page)).toHaveCount(2);
  page.once("dialog", (d) => d.accept());
  await rows(page).first().locator("button").click();
  await expect(rows(page)).toHaveCount(1);
  await expect(rows(page)).toContainText("Bread");
});

test("chy:loading shows what is running", async ({ page, room }) => {
  await open(page, room);
  await expect(page.locator("#any")).toBeHidden();
  await page.click("#slow");
  await expect(page.locator("#any")).toBeVisible();
  await expect(page.locator("#only-slow")).toBeVisible();
  await expect(page.locator("#only-add")).toBeHidden();
  await expect(page.locator("#slow")).toHaveAttribute("aria-busy", "true");
  await expect(page.locator("#count")).toHaveText("100");
  await expect(page.locator("#any")).toBeHidden();
  await expect(page.locator("#slow")).not.toHaveAttribute("aria-busy", "true");
});

test("chy:poll refreshes a live page and keeps what is typed", async ({ page, room, request }) => {
  await open(page, room);
  await expect(page.locator("#polled")).toHaveText("2 in all");
  await page.fill("#title", "half typed");
  const other = await page.context().newPage();
  await other.goto(`${room}/board`);
  await other.fill("#title", "Eggs");
  await other.click("#save");
  await expect(other.locator("#polled")).toHaveText("3 in all");
  await expect(page.locator("#polled")).toHaveText("3 in all");
  await expect(page.locator("#title")).toHaveValue("half typed");
  await expect(page.locator("#title-error")).toHaveText("");
  expect(await stayed(page)).toBe(true);
});

test("chy:poll fetches one element of a normal page", async ({ page, room }) => {
  await page.goto(`${room}/polled`);
  await mark(page);
  await page.fill("#typed-here", "stays");
  const other = await page.context().newPage();
  await other.goto(`${room}/board`);
  await other.fill("#title", "Eggs");
  await other.click("#save");
  await expect(page.locator("#total")).toHaveText("3 in all");
  await expect(page.locator("#typed-here")).toHaveValue("stays");
  expect(await stayed(page)).toBe(true);
});

test("live::refresh keeps the state of a live page", async ({ page, room }) => {
  await open(page, room);
  await page.click("#add");
  await expect(page.locator("#count")).toHaveText("2");
  const other = await page.context().newPage();
  await other.goto(`${room}/board`);
  await other.fill("#title", "Eggs");
  await other.click("#save");
  await expect(rows(page)).toHaveCount(3);
  await expect(page.locator("#count")).toHaveText("2");
});

test("an error is shown and a redirect is followed", async ({ page, room }) => {
  await open(page, room);
  await page.click("#fail");
  await expect(page.locator("#chy-toasts")).toContainText("Not this one");
  await expect(page.locator("#count")).toHaveText("0");
  await page.click("#leave");
  await expect(page).toHaveURL(/todos$/);
  await expect(page.locator("#counted")).toHaveText("2 rows");
  expect(await stayed(page)).toBe(true);
});

test("a redirect to a script does not run it", async ({ page, room }) => {
  await open(page, room);
  await page.click("#run-script");
  await expect(page.locator("#chy-toasts")).toContainText("Could not reach");
  expect(await page.evaluate(() => window.ran)).toBe(undefined);
});

test("the layout stays when moving to and from a live page", async ({ page, room }) => {
  await open(page, room);
  await page.click("#add");
  await page.click("#away");
  await expect(page.locator("#counted")).toBeVisible();
  await page.goBack();
  await expect(page.locator("#count")).toHaveText("0");
  await page.click("#add");
  await expect(page.locator("#count")).toHaveText("2");
  expect(await stayed(page)).toBe(true);
});

test("a form keeps what was typed, whatever its fields are called", async ({ page, room }) => {
  await open(page, room);
  await page.fill("#odd [name=type]", "typed");
  await page.evaluate(() => (document.querySelector("#odd").mine = true));
  await page.click("#add");
  await expect(page.locator("#count")).toHaveText("2");
  await expect(page.locator("#odd [name=type]")).toHaveValue("typed");
  expect(await page.evaluate(() => document.querySelector("#odd").mine)).toBe(true);
});
