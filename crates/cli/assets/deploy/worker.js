import { DurableObject } from "cloudflare:workers";

const PORT = 8000;
const HEALTH = "/_chy/health";
const OWN = ["CONTAINER_INSTANCE", "CONTAINER_COUNT", "CONTAINER_SLEEP_AFTER"];

const pause = (ms) => new Promise((done) => setTimeout(done, ms));

export class AppContainer extends DurableObject {
  constructor(ctx, env) {
    super(ctx, env);
    if (ctx.container.running) ctx.blockConcurrencyWhile(() => this.keepAwake());
  }

  keepAwake() {
    return this.ctx.container.setInactivityTimeout(Number(this.env.CONTAINER_SLEEP_AFTER) * 60_000);
  }

  async start() {
    const container = this.ctx.container;
    if (!container.running) {
      const settings = Object.entries(this.env).filter(([key, value]) => typeof value === "string" && !OWN.includes(key));
      container.start({
        image: container.images[`r${this.env.APP_RELEASE}`],
        instance: this.env.CONTAINER_INSTANCE,
        env: Object.fromEntries(settings),
        enableInternet: true,
      });
      container.monitor().catch((error) => console.error("the container stopped:", error)).finally(() => (this.ready = false));
      await this.keepAwake();
    }
    for (let i = 0; i < 300; i++) {
      try {
        const res = await container.getTcpPort(PORT).fetch(`http://container${HEALTH}`, { signal: AbortSignal.timeout(2000) });
        await res.body?.cancel();
        this.ready = true;
        return;
      } catch {
        if (!container.running) break;
        await pause(200);
      }
    }
    throw new Error("the app did not start");
  }

  async fetch(request) {
    if (!this.ready || !this.ctx.container.running) {
      this.starting ??= this.start().finally(() => (this.starting = null));
      try {
        await this.starting;
      } catch (error) {
        console.error(error);
        return new Response("The app is starting. Please try again.", { status: 503, headers: { "retry-after": "5" } });
      }
    }
    const url = new URL(request.url);
    const headers = new Headers(request.headers);
    const ip = headers.get("cf-connecting-ip") ?? "";
    headers.set("x-real-ip", ip);
    headers.set("x-forwarded-for", ip);
    headers.set("x-forwarded-proto", url.protocol.replace(":", ""));
    headers.set("x-forwarded-host", url.host);
    url.protocol = "http:";
    const inner = new Request(url, new Request(request, { headers, redirect: "manual" }));
    return this.ctx.container.getTcpPort(PORT).fetch(inner);
  }
}

export default {
  fetch(request, env) {
    const n = Math.floor(Math.random() * Number(env.CONTAINER_COUNT));
    return env.APP.getByName(`${env.APP_RELEASE}-${n}`).fetch(request);
  },
};
