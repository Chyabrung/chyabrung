import http from "node:http";
import { expect, mark, stayed, test } from "./app.js";

test("a link opens the page without loading it again", async ({ page, room }) => {
  await page.goto(`${room}/page/one`);
  await mark(page);
  await page.click("text=Two >> nth=0");
  await expect(page.locator("h1")).toHaveText("Two");
  await expect(page).toHaveURL(`${room}/page/two`);
  await expect(page).toHaveTitle("Two");
  expect(await stayed(page)).toBe(true);
});

test("the layout stays, with what was typed and opened in it", async ({ page, room }) => {
  await page.goto(`${room}/page/one`);
  await page.fill("#typed", "half a word");
  await page.click("summary");
  await page.evaluate(() => (document.querySelector("#nav").mine = true));
  const ticks = () => page.locator("#ticks").textContent().then(Number);
  await expect.poll(ticks).toBeGreaterThan(2);
  const before = await ticks();
  await page.evaluate((url) => chy.go(url), `${room}/page/two`);
  await expect(page.locator("h1")).toHaveText("Two");
  await expect(page.locator("#typed")).toHaveValue("half a word");
  await expect(page.locator("#active")).toHaveText("two");
  await expect(page.locator("details")).toHaveAttribute("open", "");
  expect(await page.evaluate(() => document.querySelector("#nav").mine)).toBe(true);
  await expect.poll(ticks).toBeGreaterThan(before);
});

test("scripts of the layout run once, scripts of the content every time", async ({ page, room }) => {
  await page.goto(`${room}/page/one`);
  await page.click("text=Two >> nth=0");
  await expect(page.locator("h1")).toHaveText("Two");
  await page.click("text=One >> nth=0");
  await expect(page.locator("h1")).toHaveText("One");
  expect(await page.evaluate(() => [window.layoutRuns, window.contentRuns])).toEqual([1, 2]);
});

test("back and forward show the page where it was", async ({ page, room }) => {
  await page.goto(`${room}/page/one`);
  await mark(page);
  await page.locator("#down").scrollIntoViewIfNeeded();
  const scroll = await page.evaluate(() => scrollY);
  expect(scroll).toBeGreaterThan(500);
  await page.click("#down");
  await expect(page.locator("h1")).toHaveText("Two");
  await expect.poll(() => page.evaluate(() => scrollY)).toBe(0);
  await page.goBack();
  await expect(page.locator("h1")).toHaveText("One");
  await expect.poll(() => page.evaluate(() => scrollY)).toBe(scroll);
  await page.goForward();
  await expect(page.locator("h1")).toHaveText("Two");
  expect(await stayed(page)).toBe(true);
});

test("an element with data-keep goes on", async ({ page, room }) => {
  await page.goto(`${room}/page/one`);
  await page.locator("#player input").fill("playing");
  await page.evaluate((url) => chy.go(url), `${room}/page/two`);
  await expect(page.locator("h1")).toHaveText("Two");
  await expect(page.locator("#player input")).toHaveValue("playing");
});

test("a page with another layout", async ({ page, room }) => {
  await page.goto(`${room}/page/one`);
  await page.click("text=Plain");
  await expect(page.locator("h1")).toHaveText("Plain");
  await expect(page.locator("#nav")).toHaveCount(0);
  await page.click("text=One");
  await expect(page.locator("h1")).toHaveText("One");
  await expect(page.locator("#nav")).toHaveCount(1);
  await expect.poll(() => page.locator("#ticks").textContent().then(Number)).toBeGreaterThan(1);
});

test("a link is fetched early, but not one that logs out", async ({ page, room }) => {
  await page.goto(`${room}/page/one`);
  const asked = [];
  page.on("request", (r) => asked.push(new URL(r.url()).pathname));
  await page.hover("text=Log out");
  await page.waitForTimeout(400);
  await page.hover("text=Two >> nth=0");
  await expect.poll(() => asked).toContain(`${room}/page/two`);
  expect(asked).not.toContain(`${room}/page/logout`);
  await page.click("text=Two >> nth=0");
  await expect(page.locator("h1")).toHaveText("Two");
  expect(asked.filter((p) => p === `${room}/page/two`)).toHaveLength(1);
});

test("a page can be left while it fades in", async ({ page, room }) => {
  await page.goto(`${room}/page/fade-one`);
  await mark(page);
  // Clicks as a hand does them: the browser lays the fade over the page.
  const press = async (name) => {
    const box = await page.locator(`text=${name}`).boundingBox();
    await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
  };
  await press("Fade two");
  await expect(page.locator("h1")).toHaveText("Faded two");
  await press("Fade one");
  await expect(page.locator("h1")).toHaveText("Faded one");
  expect(await stayed(page)).toBe(true);
});

test("without a connection the offline page shows", async ({ page, room, baseURL }) => {
  const style = (version) =>
    page.evaluate(
      (href) =>
        new Promise((done) => {
          const link = Object.assign(document.createElement("link"), { rel: "stylesheet", href, onload: () => done(true), onerror: () => done(false) });
          document.head.append(link);
        }),
      `/assets/site.css?v=${version}`,
    );
  // The app through a server that can go away.
  const app = new URL(baseURL);
  const server = http.createServer((req, res) => {
    const passed = http.request({ host: app.hostname, port: app.port, path: req.url, method: req.method, headers: req.headers }, (answer) => {
      res.writeHead(answer.statusCode, answer.headers);
      answer.pipe(res);
    });
    req.pipe(passed);
  });
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  try {
    await page.goto(`http://127.0.0.1:${server.address().port}${room}/page/installable`);
    await expect.poll(() => page.evaluate(() => caches.match("/_chy/offline").then(Boolean))).toBe(true);
    await expect.poll(() => page.evaluate(() => Boolean(navigator.serviceWorker.controller))).toBe(true);
    for (const version of ["old", "new"]) {
      expect(await style(version)).toBe(true);
      const kept = async () => {
        for (const name of await caches.keys()) {
          const found = await (await caches.open(name)).keys("/assets/site.css", { ignoreSearch: true });
          if (found.length) return found.map((r) => new URL(r.url).search);
        }
      };
      await expect.poll(() => page.evaluate(kept)).toEqual([`?v=${version}`]);
    }
  } finally {
    server.close();
    server.closeAllConnections();
  }
  await page.reload();
  await expect(page.locator("h1")).toHaveText("You are offline");
  expect(await style("old"), "a page from before gets the copy there is").toBe(true);
});

test("a redirect to a script does not run it", async ({ page, room }) => {
  await page.goto(`${room}/page/one`);
  const answer = page.waitForResponse((r) => r.url().endsWith("/script"));
  await page.evaluate((url) => void chy.go(url), `${room}/script`);
  await answer;
  await new Promise((done) => setTimeout(done, 500));
  expect(await page.evaluate(() => window.ran).catch(() => undefined)).toBe(undefined);
});

test("a redirect without end stops", async ({ page, room }) => {
  await page.goto(`${room}/page/one`);
  let asked = 0;
  page.on("request", (r) => r.url().endsWith("/loop") && asked++);
  await page.evaluate((url) => void chy.go(url), `${room}/loop`);
  await expect.poll(() => asked).toBeGreaterThan(20);
  await expect
    .poll(async () => {
      const before = asked;
      await new Promise((done) => setTimeout(done, 500));
      return asked - before;
    })
    .toBe(0);
  expect(asked).toBeLessThan(80);
});

test("an address with a % that means nothing", async ({ page, room }) => {
  await page.goto(`${room}/page/one`);
  await mark(page);
  await page.evaluate((url) => chy.go(url), `${room}/page/two#100%`);
  await expect(page.locator("h1")).toHaveText("Two");
  expect(await stayed(page)).toBe(true);
});

// The messages for the page after a form are sent once: that page must not be fetched twice.
for (const [what, from, to, stays] of [
  ["a new stylesheet", /site\.css\?v=\w+/, "site.css?v=next", true],
  ["a new script", "</head>", '<script src="/assets/new.js"></script></head>', false],
]) {
  test(`a message after a form shows after a deploy with ${what}`, async ({ page, room }) => {
    await page.route("**/assets/new.js", (route) => route.fulfill({ contentType: "text/javascript", body: "window.newScript = true" }));
    await page.goto(`${room}/todos`);
    await mark(page);
    await page.route("**/todos", async (route) => {
      if (route.request().method() !== "GET") return route.continue();
      const response = await route.fetch();
      await route.fulfill({ response, body: (await response.text()).replace(from, to) });
    });
    await page.evaluate(() => document.querySelector("#new").removeAttribute("data-update"));
    await page.fill("#new [name=title]", "Eggs");
    await page.click("text=Add");
    await expect(page.locator("#chy-toasts")).toContainText("Todo added");
    await expect(page.locator("#rows li")).toHaveText(["Milk", "Bread", "Eggs"]);
    await expect(page).toHaveURL(/\/todos$/);
    if (stays) {
      expect(await stayed(page)).toBe(true);
      expect(await page.evaluate(() => [...document.querySelectorAll("link[rel=stylesheet]")].map((l) => new URL(l.href).search))).toEqual(["?v=next"]);
    } else {
      expect(await page.evaluate(() => window.newScript)).toBe(true);
      await page.click("text=Two >> nth=0");
      await expect(page.locator("h1")).toHaveText("Two");
      await page.goBack();
      await expect(page.locator("h1")).toHaveText("Todos");
    }
  });
}

test("parts and components of another site are not started", async ({ page, room }) => {
  const other = "http://other.test";
  const asked = [];
  await page.route(`${other}/**`, (route) => {
    asked.push(route.request().url());
    return route.fulfill({ headers: { "access-control-allow-origin": "*", "access-control-allow-headers": "*" }, contentType: "text/html", body: "<script>window.ran = true</script>" });
  });
  await page.route("**/page/two", async (route) => {
    const response = await route.fetch();
    const parts = `<p id="other" data-load="${other}/part"></p><p data-live="${other}/live"></p><p data-react="A" data-props="{}" data-src="${other}/a.js"></p><p data-react="B" data-props="{}" data-src="/assets/b.js"></p>`;
    await route.fulfill({ response, body: (await response.text()).replace("</h1>", `</h1>${parts}`) });
  });
  page.on("request", (r) => r.url().endsWith("/assets/b.js") && asked.push(r.url()));
  await page.goto(`${room}/page/two`);
  await expect(page.locator("#other")).toHaveAttribute("data-failed-load", "");
  await page.waitForTimeout(300);
  expect(asked).toEqual([]);
});

test("a file keeps its name, in any letters", async ({ page, room }) => {
  for (const [header, name] of [
    ["attachment; filename=\"_.txt\"; filename*=UTF-8''%E0%A4%A8.txt", "न.txt"],
    ['attachment; filename="my file.txt"', "my file.txt"],
    ["attachment; filename=plain.txt", "plain.txt"],
  ]) {
    await page.goto(`${room}/todos`);
    await page.evaluate(() => document.querySelector("#new").removeAttribute("data-update"));
    await page.route("**/todos", (route) =>
      route.request().method() === "POST" ? route.fulfill({ contentType: "text/plain", headers: { "content-disposition": header }, body: "x" }) : route.continue(),
    );
    const download = page.waitForEvent("download");
    await page.click("text=Add");
    expect((await download).suggestedFilename()).toBe(name);
    await page.unroute("**/todos");
  }
});
