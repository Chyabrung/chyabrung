//! Tests in a real browser: Chrome, Edge or Chromium, controlled through the
//! Chrome DevTools Protocol. It has to be installed, but nothing else.

use crate::{TestClient, TestFile, TestServer};
use base64::Engine;
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::panic::Location;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::net::TcpStream;
use tokio::sync::oneshot;
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

/// How long to wait for something to appear on the page.
const PATIENCE: Duration = Duration::from_secs(5);
/// How long to wait for the browser itself, also on a busy computer.
const START: Duration = Duration::from_secs(30);
const PAGE: &str = include_str!("browser.js");

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
type At = &'static Location<'static>;

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(|e| e.into_inner())
}

/// A page in a real browser, made by [`TestClient::visit`].
///
/// Everything waits: `click` until the button is there, `assert_see` until
/// the text is, for up to 5 seconds. A step that fails saves a picture of the
/// page and says where.
///
/// A field is found by its label, `name`, `id` or placeholder, and what you
/// click by its text or label. Both can also be a CSS selector.
#[derive(Debug)]
pub struct BrowserPage {
    tab: Tab,
    server: TestServer,
    // After `tab`, so that the connection is closed first.
    chrome: Chrome,
}

impl TestClient {
    /// Open a page of the app in a real browser, with the cookies of this
    /// client. Each call starts a browser of its own, like another visitor:
    ///
    /// ```ignore
    /// let page = client.visit("/login").await;
    /// page.fill("Email", "ann@example.com").await;
    /// page.fill("Password", "secret").await;
    /// page.click("Log in").await;
    /// page.assert_see("Welcome, Ann").await;
    /// ```
    ///
    /// # Panics
    ///
    /// When there is no Chrome, Edge or Chromium. Set `CHROME_PATH` if it is
    /// in an unusual place.
    #[track_caller]
    pub fn visit<'a>(&'a self, path: &'a str) -> impl Future<Output = BrowserPage> + 'a {
        let at = Location::caller();
        async move {
            let cookies: Vec<Value> = {
                let jar = self.lock();
                jar.iter().map(|(name, value)| json!({ "name": name, "value": value, "httpOnly": name != "chy_csrf" })).collect()
            };
            match BrowserPage::open(self.serve().await, cookies).await {
                Ok(page) => {
                    page.go(at, path).await;
                    page
                }
                Err(e) => panic!("{at}: the browser did not start: {e}"),
            }
        }
    }
}

impl BrowserPage {
    async fn open(server: TestServer, mut cookies: Vec<Value>) -> Result<Self, String> {
        let chrome = Chrome::start()?;
        let tab = Tab::open(&chrome.address().await?).await?;
        for cookie in &mut cookies {
            cookie["url"] = server.url("/").into();
        }
        tab.call("Network.setCookies", json!({ "cookies": cookies }))
            .await?;
        Ok(Self {
            tab,
            server,
            chrome,
        })
    }

    /// Open another page of the app in this browser.
    #[track_caller]
    pub fn visit<'a>(&'a self, path: &'a str) -> impl Future<Output = &'a Self> + 'a {
        let at = Location::caller();
        async move {
            self.go(at, path).await;
            self
        }
    }

    async fn go(&self, at: At, path: &str) {
        let answer = self
            .tab
            .call("Page.navigate", json!({ "url": self.server.url(path) }))
            .await;
        match answer {
            Ok(v) if v["errorText"].is_string() => {
                self.fail(at, &format!("{path} did not open: {}", v["errorText"]))
                    .await
            }
            Ok(_) => {}
            Err(e) => self.fail(at, &format!("{path} did not open: {e}")).await,
        }
        let ready = || async {
            self.page::<bool>("ready()").await.and_then(|ready| {
                ready
                    .then_some(())
                    .ok_or_else(|| "it is still loading".into())
            })
        };
        if let Err(e) = wait(START, ready).await {
            self.fail(at, &format!("{path} did not open: {e}")).await;
        }
        self.settle().await;
    }

    /// Click a button, a link or something else with this text.
    #[track_caller]
    pub fn click<'a>(&'a self, what: &'a str) -> impl Future<Output = &'a Self> + 'a {
        let at = Location::caller();
        async move {
            self.click_on(at, what, "clickable").await;
            self
        }
    }

    async fn click_on(&self, at: At, what: &str, kind: &str) {
        let script = format!("point({}, {})", json!(what), json!(kind));
        let point = self
            .step(at, &format!("can't click {what:?}"), &script)
            .await;
        let mut mouse = json!({ "type": "mouseMoved", "x": point["x"], "y": point["y"], "button": "none", "clickCount": 0 });
        self.input(at, "Input.dispatchMouseEvent", mouse.clone())
            .await;
        mouse["button"] = "left".into();
        mouse["clickCount"] = 1.into();
        for kind in ["mousePressed", "mouseReleased"] {
            mouse["type"] = kind.into();
            self.input(at, "Input.dispatchMouseEvent", mouse.clone())
                .await;
        }
        self.settle().await;
    }

    /// Type `value` in a field, in place of what is there.
    #[track_caller]
    pub fn fill<'a>(
        &'a self,
        field: &'a str,
        value: &'a str,
    ) -> impl Future<Output = &'a Self> + 'a {
        let at = Location::caller();
        async move {
            let done = self
                .step(
                    at,
                    &format!("can't fill {field:?}"),
                    &format!("focus({}, {})", json!(field), json!(value)),
                )
                .await;
            if done["typed"] == false && !value.is_empty() {
                self.input(at, "Input.insertText", json!({ "text": value }))
                    .await;
            }
            self.settle().await;
            self
        }
    }

    /// Turn a checkbox on.
    #[track_caller]
    pub fn check<'a>(&'a self, field: &'a str) -> impl Future<Output = &'a Self> + 'a {
        self.set_checked(Location::caller(), field, true)
    }

    /// Turn a checkbox off.
    #[track_caller]
    pub fn uncheck<'a>(&'a self, field: &'a str) -> impl Future<Output = &'a Self> + 'a {
        self.set_checked(Location::caller(), field, false)
    }

    async fn set_checked(&self, at: At, field: &str, on: bool) -> &Self {
        let script = format!("checked({})", json!(field));
        if self
            .step(at, &format!("can't check {field:?}"), &script)
            .await["checked"]
            != on
        {
            self.click_on(at, field, "field").await;
        }
        self
    }

    /// Choose an option of a list or of radio buttons, by its text or value.
    #[track_caller]
    pub fn select<'a>(
        &'a self,
        field: &'a str,
        option: &'a str,
    ) -> impl Future<Output = &'a Self> + 'a {
        let at = Location::caller();
        async move {
            self.step(
                at,
                &format!("can't choose {option:?}"),
                &format!("select({}, {})", json!(field), json!(option)),
            )
            .await;
            self.settle().await;
            self
        }
    }

    /// Put a file in a file field: `page.attach("Photo", TestFile::image("me.png"))`.
    #[track_caller]
    pub fn attach<'a>(
        &'a self,
        field: &'a str,
        file: TestFile,
    ) -> impl Future<Output = &'a Self> + 'a {
        let at = Location::caller();
        async move {
            let result = async {
                let folder = self.chrome.profile.join(format!("test-files-{}", unique()));
                let path =
                    folder.join(Path::new(&file.name).file_name().unwrap_or("file".as_ref()));
                std::fs::create_dir_all(&folder)
                    .and_then(|()| std::fs::write(&path, &file.data))
                    .map_err(|e| e.to_string())?;
                let find = || async {
                    let script = format!("{PAGE}.file({})", json!(field));
                    let found = self
                        .tab
                        .call("Runtime.evaluate", json!({ "expression": script }))
                        .await?;
                    found["result"]["objectId"]
                        .as_str()
                        .map(String::from)
                        .ok_or_else(|| format!("there is no field {field:?}"))
                };
                let id = wait(PATIENCE, find).await?;
                self.tab
                    .call(
                        "DOM.setFileInputFiles",
                        json!({ "files": [path], "objectId": id }),
                    )
                    .await
            };
            if let Err(e) = result.await {
                self.fail(at, &format!("can't attach a file: {e}")).await;
            }
            self.settle().await;
            self
        }
    }

    /// Press a key: `Enter`, `Escape`, `Tab`, `Space`, `Backspace`, `Delete`,
    /// `ArrowDown` and the other arrows, or one character.
    #[track_caller]
    pub fn press<'a>(&'a self, key: &'a str) -> impl Future<Output = &'a Self> + 'a {
        let at = Location::caller();
        async move {
            let Some((name, code, text)) = key_of(key) else {
                self.fail(at, &format!("there is no key {key:?}")).await;
            };
            let mut event = json!({ "type": "keyDown", "key": name, "code": key, "windowsVirtualKeyCode": code });
            if !text.is_empty() {
                event["text"] = text.into();
            }
            self.input(at, "Input.dispatchKeyEvent", event).await;
            self.input(
                at,
                "Input.dispatchKeyEvent",
                json!({ "type": "keyUp", "key": name, "code": key, "windowsVirtualKeyCode": code }),
            )
            .await;
            self.settle().await;
            self
        }
    }

    /// Change the size of the window: `page.resize(390, 844)` is a phone.
    #[track_caller]
    pub fn resize(&self, width: u32, height: u32) -> impl Future<Output = &Self> + '_ {
        let at = Location::caller();
        async move {
            let size = json!({ "width": width, "height": height, "deviceScaleFactor": 0, "mobile": false });
            self.input(at, "Emulation.setDeviceMetricsOverride", size)
                .await;
            self.settle().await;
            self
        }
    }

    /// Wait until the page shows `text`.
    #[track_caller]
    pub fn assert_see<'a>(&'a self, text: &'a str) -> impl Future<Output = &'a Self> + 'a {
        let at = Location::caller();
        async move {
            let see = || async {
                let shown = self.page::<String>("text()").await?;
                shown
                    .contains(text)
                    .then_some(())
                    .ok_or_else(|| format!("the page does not show {text:?}. It shows:\n{shown}"))
            };
            self.expect(at, see).await
        }
    }

    /// Wait until the page does not show `text`.
    #[track_caller]
    pub fn assert_dont_see<'a>(&'a self, text: &'a str) -> impl Future<Output = &'a Self> + 'a {
        let at = Location::caller();
        async move {
            let gone = || async {
                let shown = self.page::<String>("text()").await?;
                (!shown.contains(text))
                    .then_some(())
                    .ok_or_else(|| format!("the page still shows {text:?}:\n{shown}"))
            };
            self.expect(at, gone).await
        }
    }

    /// Wait until the browser is at this path, with the part after `?` if there is one.
    #[track_caller]
    pub fn assert_path<'a>(&'a self, path: &'a str) -> impl Future<Output = &'a Self> + 'a {
        let at = Location::caller();
        async move {
            let there = || async {
                let script = if path.contains('?') {
                    "location.pathname + location.search"
                } else {
                    "location.pathname"
                };
                let now: String = self.evaluate(script).await?;
                (now == path)
                    .then_some(())
                    .ok_or_else(|| format!("the browser is at {now}, not at {path}"))
            };
            self.expect(at, there).await
        }
    }

    /// Wait until a field has this value.
    #[track_caller]
    pub fn assert_value<'a>(
        &'a self,
        field: &'a str,
        value: &'a str,
    ) -> impl Future<Output = &'a Self> + 'a {
        let at = Location::caller();
        async move {
            let has = || async {
                let now = self
                    .page::<Value>(&format!("value({})", json!(field)))
                    .await
                    .and_then(problem)?;
                (now["value"] == value)
                    .then_some(())
                    .ok_or_else(|| format!("{field:?} is {}, not {value:?}", now["value"]))
            };
            self.expect(at, has).await
        }
    }

    /// Assert that no JavaScript or Rust script failed since the browser started.
    #[track_caller]
    pub fn assert_no_errors(&self) -> impl Future<Output = &Self> + '_ {
        let at = Location::caller();
        async move {
            let errors = lock(&self.tab.shared.errors).join("\n");
            if !errors.is_empty() {
                self.fail(at, &format!("errors in the page:\n{errors}"))
                    .await;
            }
            self
        }
    }

    /// Assert that people who use a screen reader can use the page: pictures
    /// have an `alt`, fields a label, links and buttons a name, and the page a
    /// title and a language. It finds common mistakes, not all of them.
    #[track_caller]
    pub fn assert_accessible(&self) -> impl Future<Output = &Self> + '_ {
        let at = Location::caller();
        async move {
            match self.page::<Vec<String>>("barriers()").await {
                Ok(found) if found.is_empty() => {}
                Ok(found) => {
                    self.fail(
                        at,
                        &format!("not everybody can use this page:\n  {}", found.join("\n  ")),
                    )
                    .await
                }
                Err(e) => self.fail(at, &e).await,
            }
            self
        }
    }

    /// The text the page shows.
    #[track_caller]
    pub fn text(&self) -> impl Future<Output = String> + '_ {
        self.done(Location::caller(), "text()")
    }

    async fn done(&self, at: At, script: &'static str) -> String {
        match self.page(script).await {
            Ok(text) => text,
            Err(e) => self.fail(at, &e).await,
        }
    }

    /// The value of a JavaScript expression: `page.run::<u32>("document.images.length")`.
    #[track_caller]
    pub fn run<'a, T: DeserializeOwned + 'a>(
        &'a self,
        script: &'a str,
    ) -> impl Future<Output = T> + 'a {
        let at = Location::caller();
        async move {
            match self.evaluate(script).await {
                Ok(value) => value,
                Err(e) => self.fail(at, &e).await,
            }
        }
    }

    /// Save a picture of the page as a PNG file.
    #[track_caller]
    pub fn screenshot<'a>(
        &'a self,
        file: impl AsRef<Path> + 'a,
    ) -> impl Future<Output = &'a Self> + 'a {
        let at = Location::caller();
        async move {
            if let Err(e) = self.save_picture(file.as_ref()).await {
                panic!("{at}: the picture was not saved: {e}");
            }
            self
        }
    }

    async fn save_picture(&self, file: &Path) -> Result<(), String> {
        let picture = self
            .tab
            .call("Page.captureScreenshot", json!({ "format": "png" }))
            .await?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(picture["data"].as_str().unwrap_or_default())
            .map_err(|e| e.to_string())?;
        std::fs::create_dir_all(file.parent().unwrap_or(Path::new("")))
            .and_then(|()| std::fs::write(file, bytes))
            .map_err(|e| e.to_string())
    }

    /// End the test, with a picture of the page.
    async fn fail(&self, at: At, why: &str) -> ! {
        let file = picture_file();
        let picture = match self.save_picture(&file).await {
            Ok(()) => format!("\nA picture of the page: {}", file.display()),
            Err(_) => String::new(),
        };
        panic!("{at}: {why}{picture}")
    }

    async fn input(&self, at: At, method: &str, params: Value) {
        if let Err(e) = self.tab.call(method, params).await {
            self.fail(at, &e).await;
        }
    }

    async fn expect<F: Future<Output = Result<(), String>>>(
        &self,
        at: At,
        check: impl Fn() -> F,
    ) -> &Self {
        if let Err(why) = wait(PATIENCE, check).await {
            self.fail(at, &why).await;
        }
        self
    }

    /// Run a function of `browser.js` until it has no `problem`.
    async fn step(&self, at: At, goal: &str, script: &str) -> Value {
        match wait(PATIENCE, || async {
            self.page::<Value>(script).await.and_then(problem)
        })
        .await
        {
            Ok(value) => value,
            Err(why) => self.fail(at, &format!("{goal}: {why}")).await,
        }
    }

    async fn page<T: DeserializeOwned>(&self, script: &str) -> Result<T, String> {
        self.evaluate(&format!("{PAGE}.{script}")).await
    }

    async fn evaluate<T: DeserializeOwned>(&self, script: &str) -> Result<T, String> {
        let params = json!({ "expression": script, "returnByValue": true, "awaitPromise": true, "userGesture": true });
        let answer = self.tab.call("Runtime.evaluate", params).await?;
        if let Some(e) = answer.get("exceptionDetails") {
            return Err(format!("the script failed: {}", exception(e)));
        }
        let value = answer["result"]
            .get("value")
            .cloned()
            .unwrap_or(Value::Null);
        serde_json::from_value(value.clone()).map_err(|e| format!("the script gave {value}: {e}"))
    }

    /// Give the page time to react: until nothing is loading, for up to 2 seconds.
    async fn settle(&self) {
        tokio::time::sleep(Duration::from_millis(30)).await;
        let quiet = || async {
            let loading = !lock(&self.tab.shared.loading).is_empty();
            (!loading && self.page::<bool>("ready()").await?)
                .then_some(())
                .ok_or_else(String::new)
        };
        let _ = wait(Duration::from_secs(2), quiet).await;
    }
}

fn problem(value: Value) -> Result<Value, String> {
    match value["problem"].as_str() {
        Some(why) => Err(why.to_string()),
        None => Ok(value),
    }
}

/// Try until it works, or give the last reason why it did not.
async fn wait<T, F: Future<Output = Result<T, String>>>(
    patience: Duration,
    check: impl Fn() -> F,
) -> Result<T, String> {
    let end = Instant::now() + patience;
    loop {
        match check().await {
            Err(_) if Instant::now() < end => tokio::time::sleep(Duration::from_millis(25)).await,
            done => return done,
        }
    }
}

/// The name, the number and the text of a key.
fn key_of(key: &str) -> Option<(&str, u32, &str)> {
    Some(match key {
        "Enter" => (key, 13, "\r"),
        "Tab" => (key, 9, ""),
        "Escape" => (key, 27, ""),
        "Space" => (" ", 32, " "),
        "Backspace" => (key, 8, ""),
        "Delete" => (key, 46, ""),
        "Home" => (key, 36, ""),
        "End" => (key, 35, ""),
        "PageUp" => (key, 33, ""),
        "PageDown" => (key, 34, ""),
        "ArrowLeft" => (key, 37, ""),
        "ArrowUp" => (key, 38, ""),
        "ArrowRight" => (key, 39, ""),
        "ArrowDown" => (key, 40, ""),
        _ => {
            let mut chars = key.chars();
            let (c, None) = (chars.next()?, chars.next()) else {
                return None;
            };
            (
                key,
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_uppercase() as u32
                } else {
                    0
                },
                key,
            )
        }
    })
}

fn exception(details: &Value) -> String {
    let text = details["exception"]["description"]
        .as_str()
        .or(details["text"].as_str());
    text.unwrap_or("unknown error").to_string()
}

/// `target/test-screenshots/<name of the test>.png`.
fn picture_file() -> PathBuf {
    // The test program is in target/debug/deps.
    let target = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.ancestors().nth(3).map(Path::to_path_buf));
    let thread = std::thread::current();
    let name: String = thread
        .name()
        .unwrap_or("test")
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    target
        .unwrap_or_else(std::env::temp_dir)
        .join("test-screenshots")
        .join(format!("{name}.png"))
}

fn unique() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!(
        "{}-{time}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

/// The browser program, with a profile of its own. Dropping it ends the program.
#[derive(Debug)]
struct Chrome {
    process: Child,
    profile: PathBuf,
}

impl Chrome {
    fn start() -> Result<Self, String> {
        let program = find_chrome()?;
        let profile = std::env::temp_dir().join(format!("chy-browser-{}", unique()));
        std::fs::create_dir_all(&profile)
            .map_err(|e| format!("can't make {}: {e}", profile.display()))?;
        let mut command = Command::new(&program);
        command
            .arg(format!("--user-data-dir={}", profile.display()))
            .args([
                "--headless=new",
                "--remote-debugging-port=0",
                "--window-size=1280,800",
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-background-networking",
                "--disable-component-update",
                "--disable-default-apps",
                "--disable-dev-shm-usage",
                "--disable-extensions",
                "--disable-sync",
                "--disable-features=Translate",
                "--password-store=basic",
                "--use-mock-keychain",
                "--mute-audio",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // The sandbox does not work in most containers, and only pages of the app are opened.
        if std::env::var_os("CI").is_some() {
            command.arg("--no-sandbox");
        }
        let process = command.arg("about:blank").spawn().map_err(|e| {
            let _ = std::fs::remove_dir_all(&profile);
            format!("can't run {}: {e}", program.display())
        })?;
        Ok(Self { process, profile })
    }

    /// Where to control it. The browser writes that in a file when it is ready.
    async fn address(&self) -> Result<String, String> {
        let read = || async {
            let text = std::fs::read_to_string(self.profile.join("DevToolsActivePort"))
                .unwrap_or_default();
            match text.split_once('\n') {
                Some((port, path)) if path.starts_with('/') => {
                    Ok(format!("ws://127.0.0.1:{}{}", port.trim(), path.trim()))
                }
                _ => Err("it does not answer".to_string()),
            }
        };
        wait(START, read).await
    }
}

impl Drop for Chrome {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
        // Its other processes need a moment to let go of the files.
        for _ in 0..40 {
            match std::fs::remove_dir_all(&self.profile) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    std::thread::sleep(Duration::from_millis(50))
                }
                _ => return,
            }
        }
    }
}

fn find_chrome() -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("CHROME_PATH").filter(|p| !p.is_empty()) {
        let path = PathBuf::from(path);
        return if path.is_file() {
            Ok(path)
        } else {
            Err(format!(
                "CHROME_PATH is {}, which is not a file",
                path.display()
            ))
        };
    }
    let mut places: Vec<PathBuf> = Vec::new();
    if cfg!(windows) {
        for root in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"]
            .iter()
            .filter_map(std::env::var_os)
        {
            for program in [
                "Google/Chrome/Application/chrome.exe",
                "Microsoft/Edge/Application/msedge.exe",
                "Chromium/Application/chrome.exe",
            ] {
                places.push(Path::new(&root).join(program));
            }
        }
        // Chrome before Edge, wherever they are.
        places.sort_by_key(|p| p.ends_with("msedge.exe"));
    } else if cfg!(target_os = "macos") {
        for name in ["Google Chrome", "Chromium", "Microsoft Edge"] {
            places.push(format!("/Applications/{name}.app/Contents/MacOS/{name}").into());
        }
    } else {
        let path = std::env::var_os("PATH").unwrap_or_default();
        for name in [
            "google-chrome",
            "google-chrome-stable",
            "chromium",
            "chromium-browser",
            "microsoft-edge",
        ] {
            places.extend(std::env::split_paths(&path).map(|folder| folder.join(name)));
        }
    }
    places.into_iter().find(|p| p.is_file()).ok_or_else(|| {
        "Chrome, Edge or Chromium is needed. Install one, or set CHROME_PATH to the program"
            .to_string()
    })
}

/// What the task that reads from the browser shares with the page.
#[derive(Debug, Default)]
struct Shared {
    waiting: Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>,
    errors: Mutex<Vec<String>>,
    /// Requests of the page that are not finished.
    loading: Mutex<HashSet<String>>,
}

/// One tab, and the connection that controls it.
#[derive(Debug)]
struct Tab {
    sink: Arc<tokio::sync::Mutex<SplitSink<Socket, Message>>>,
    shared: Arc<Shared>,
    next: AtomicU64,
    session: String,
    reader: tokio::task::JoinHandle<()>,
}

impl Drop for Tab {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

impl Tab {
    async fn open(address: &str) -> Result<Self, String> {
        let (socket, _) = tokio_tungstenite::connect_async(address)
            .await
            .map_err(|e| e.to_string())?;
        let (sink, stream) = socket.split();
        let (sink, shared) = (
            Arc::new(tokio::sync::Mutex::new(sink)),
            Arc::<Shared>::default(),
        );
        let reader = tokio::spawn(read(stream, sink.clone(), shared.clone()));
        let mut tab = Self {
            sink,
            shared,
            next: AtomicU64::new(1),
            session: String::new(),
            reader,
        };
        let target = tab
            .call("Target.createTarget", json!({ "url": "about:blank" }))
            .await?;
        let session = tab
            .call(
                "Target.attachToTarget",
                json!({ "targetId": target["targetId"], "flatten": true }),
            )
            .await?;
        tab.session = session["sessionId"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        for domain in ["Page", "Runtime", "Network"] {
            tab.call(&format!("{domain}.enable"), json!({})).await?;
        }
        Ok(tab)
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (send, answer) = oneshot::channel();
        lock(&self.shared.waiting).insert(id, send);
        let mut message = json!({ "id": id, "method": method, "params": params });
        if !self.session.is_empty() {
            message["sessionId"] = self.session.as_str().into();
        }
        self.sink
            .lock()
            .await
            .send(Message::Text(message.to_string()))
            .await
            .map_err(|e| format!("the browser stopped: {e}"))?;
        match tokio::time::timeout(START, answer).await {
            Ok(Ok(answer)) => answer,
            Ok(Err(_)) => Err("the browser stopped".into()),
            Err(_) => Err(format!("the browser did not answer to {method}")),
        }
    }
}

async fn read(
    mut stream: SplitStream<Socket>,
    sink: Arc<tokio::sync::Mutex<SplitSink<Socket, Message>>>,
    shared: Arc<Shared>,
) {
    while let Some(Ok(message)) = stream.next().await {
        let Message::Text(text) = message else {
            continue;
        };
        let Ok(mut message) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        if let Some(id) = message["id"].as_u64() {
            if let Some(waiting) = lock(&shared.waiting).remove(&id) {
                let answer = match message["error"]["message"].as_str() {
                    Some(e) => Err(e.to_string()),
                    None => Ok(message["result"].take()),
                };
                let _ = waiting.send(answer);
            }
            continue;
        }
        let params = &message["params"];
        let request = || params["requestId"].as_str().unwrap_or_default().to_string();
        match message["method"].as_str().unwrap_or_default() {
            // A connection that stays open is not something to wait for.
            "Network.requestWillBeSent" if params["type"] != "EventSource" => {
                lock(&shared.loading).insert(request());
            }
            "Network.loadingFinished" | "Network.loadingFailed" => {
                lock(&shared.loading).remove(&request());
            }
            "Runtime.exceptionThrown" => {
                lock(&shared.errors).push(exception(&params["exceptionDetails"]))
            }
            "Runtime.consoleAPICalled" if params["type"] == "error" => {
                let parts = params["args"].as_array().into_iter().flatten();
                let parts = parts.map(|a| {
                    a["description"]
                        .as_str()
                        .or(a["value"].as_str())
                        .map_or_else(|| a["value"].to_string(), String::from)
                });
                lock(&shared.errors).push(parts.collect::<Vec<_>>().join(" "));
            }
            // Say yes to `confirm(..)`, and close `alert(..)`: the page stands still until then.
            "Page.javascriptDialogOpening" => {
                let yes = json!({ "id": 0, "sessionId": message["sessionId"], "method": "Page.handleJavaScriptDialog", "params": { "accept": true } });
                let _ = sink.lock().await.send(Message::Text(yes.to_string())).await;
            }
            _ => {}
        }
    }
    // Nobody will answer anymore.
    lock(&shared.waiting).clear();
}
