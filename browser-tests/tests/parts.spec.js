import { expect, mark, stayed, test } from "./app.js";

const rows = (page) => page.locator("#rows li");

test("a form changes only its part and shows a toast", async ({ page, room }) => {
  await page.goto(`${room}/todos`);
  await expect(page.locator("#counted")).toHaveText("2 rows");
  await mark(page);
  await page.fill("#typed", "stays");
  await page.fill("#new [name=title]", "Eggs");
  await page.click("text=Add");
  await expect(rows(page)).toHaveText(["Milk", "Bread", "Eggs"]);
  await expect(page.locator("#chy-toasts")).toContainText("Todo added");
  await expect(page.locator("#new [name=title]")).toHaveValue("");
  await expect(page.locator("#typed")).toHaveValue("stays");
  // The Rust script of the part ran again.
  await expect(page.locator("#counted")).toHaveText("3 rows");
  expect(await stayed(page)).toBe(true);
});

test("a wrong form shows its messages in place", async ({ page, room }) => {
  await page.goto(`${room}/todos`);
  await mark(page);
  await page.click("text=Add");
  await expect(page.locator("#title-error")).toHaveText("Please enter a title");
  await expect(rows(page)).toHaveCount(2);
  await page.fill("#new [name=title]", "Eggs");
  await page.click("text=Add");
  await expect(rows(page)).toHaveCount(3);
  await expect(page.locator("#title-error")).toHaveCount(0);
  expect(await stayed(page)).toBe(true);
});

test("a dialog stays open for its messages and closes when all is well", async ({ page, room }) => {
  await page.goto(`${room}/todos`);
  await page.click("text=In a dialog");
  const dialog = page.locator("#dialog");
  await expect(dialog).toBeVisible();
  await dialog.locator("text=Save").click();
  await expect(page.locator("#dialog-error")).toHaveText("Please enter a title");
  await expect(dialog).toBeVisible();
  await dialog.locator("[name=title]").fill("Eggs");
  await dialog.locator("text=Save").click();
  await expect(dialog).toBeHidden();
  await expect(rows(page)).toHaveCount(3);
  await page.click("text=In a dialog");
  await expect(page.locator("#dialog-error")).toHaveText("");
  await dialog.locator("[data-close]").click();
  await expect(dialog).toBeHidden();
});

test("searching keeps the cursor where it is", async ({ page, room }) => {
  await page.goto(`${room}/todos`);
  await page.locator("[type=search]").pressSequentially("mil", { delay: 60 });
  await expect(rows(page)).toHaveText(["Milk"]);
  await expect(page).toHaveURL(/q=mil/);
  await page.keyboard.type("k");
  await expect(page.locator("[type=search]")).toHaveValue("milk");
  await expect(page).toHaveURL(/q=milk/);
});

test("what one visitor does shows for another", async ({ page, room, browser }) => {
  await page.goto(`${room}/todos`);
  const other = await (await browser.newContext()).newPage();
  await other.goto(new URL(`${room}/todos`, page.url()).href);
  // Listening starts a moment after the page is there.
  await page.waitForTimeout(500);
  await other.fill("#new [name=title]", "Eggs");
  await other.click("text=Add");
  await expect(rows(page)).toHaveText(["Milk", "Bread", "Eggs"]);
  await page.request.get(`${room}/say`);
  await expect(rows(page).last()).toHaveText("From the server");
  await expect(page.locator("#chy-toasts")).toContainText("Something happened");
  await other.context().close();
});

test("a list grows while scrolling", async ({ page, room }) => {
  await page.goto(`${room}/list`);
  const items = page.locator("#items li");
  await expect(items).toHaveCount(20);
  await items.last().scrollIntoViewIfNeeded();
  await expect(items).toHaveCount(40);
  await items.last().scrollIntoViewIfNeeded();
  await expect(items).toHaveCount(60);
  await expect(page.locator("text=Load more")).toHaveCount(0);
  await expect(items.last()).toHaveText("Item 60");
});

test("a part loads when it comes into view", async ({ page, room }) => {
  await page.goto(`${room}/page/parts`);
  await page.waitForTimeout(300);
  await expect(page.locator("[data-load]")).toHaveText("Loading");
  await page.locator("[data-load]").scrollIntoViewIfNeeded();
  await expect(page.locator(".part")).toHaveText("Lazy part");
});

for (const first of [true, false]) {
  test(`slow parts come later, ${first ? "on the first page" : "after a link"}`, async ({ page, room }) => {
    if (first) await page.goto(`${room}/stream`, { waitUntil: "commit" });
    else {
      await page.goto(`${room}/page/one`);
      await page.click("text=Stream");
    }
    await expect(page.locator("h1")).toHaveText("Stream");
    await expect(page.locator(".part")).toHaveText(["Quick part"]);
    await expect(page.locator("[data-later=slow]")).toHaveText("Loading slow");
    // In development the error takes the place of a part that failed.
    await expect(page.locator("main")).toContainText("This part fails on purpose");
    await expect(page.locator(".part")).toHaveText(["Slow part", "Quick part"]);
  });
}

test("a page can be left before its slow parts are there", async ({ page, room }) => {
  await page.goto(`${room}/page/two`);
  await page.click("text=Stream");
  await expect(page.locator(".part")).toHaveText(["Quick part"]);
  await page.click("text=Two >> nth=0");
  await expect(page.locator("h1")).toHaveText("Two");
  await page.waitForTimeout(1200);
  await expect(page.locator(".part")).toHaveCount(0);
  await expect(page.locator("h1")).toHaveText("Two");
});

test("a form is emptied, also with a field called reset", async ({ page, room }) => {
  await page.goto(`${room}/page/odd`);
  await page.fill("[name=title]", "Eggs");
  await page.click("text=Save");
  await expect(page.locator("#rows li")).toHaveCount(3);
  await expect(page.locator("[name=title]")).toHaveValue("");
});
