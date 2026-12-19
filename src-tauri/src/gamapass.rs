//! GamaPass login, carried out inside the app.
//!
//! A GamaPass account cannot be signed in over HTTP the way a beanfun account
//! can — the password check and the reCAPTCHA token belong to Gamania's own
//! page and only work on their origin. So their page is opened in a window the
//! user does not see, and an injected script drives it with what was typed into
//! our form.
//!
//! What makes this worth doing out of sight is that Gamania remembers a device:
//! a *password* login with 保持登入狀態 ticked leaves a session on their side,
//! and the next visit lands on an account list where one click signs in — no
//! password, no second factor. That state lives in this window's cookies, which
//! is why only beanfun's are cleared between logins. A passkey login is never
//! remembered (their page does not send the flag with it), so passkeys are
//! declined here rather than offered.
//!
//! Two things can still need the person. A verification code is asked for in
//! our own page and typed into theirs. Anything else the script does not
//! recognise — an image challenge, a wrong password, a redesign — brings the
//! window out over the login page's own content area, as it is, to be dealt
//! with by hand.
//!
//! The login's result stays in that window. Unlike QR — where the sign-in
//! happens on a phone and our own client can still finish on the session key —
//! GamaPass hands `bfWebToken` to the browser that performed it and to nobody
//! else, so the token is read out of the window's cookies and written into our
//! jar. That cookie is also the only sound signal that it worked: the page
//! returns to beanfun whether the sign-in succeeded or failed.

use reqwest_cookie_store::CookieStoreMutex;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{
    AppHandle, Manager, PhysicalPosition, Runtime, Url, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
};

use crate::browser;
use crate::overlay::{self, Region};

const LABEL_PREFIX: &str = "gamapass-";
/// Short enough that the window keeps up when the main window is dragged.
const POLL_INTERVAL: Duration = Duration::from_millis(80);
/// How often the page is asked where it is and the cookies are read. Far rarer
/// than the poll: each waits on a callback that runs on the main thread, and a
/// login takes seconds at best.
const ASK_EVERY: Duration = Duration::from_millis(600);
/// Long enough to wait for a text message and type it in.
const TIMEOUT: Duration = Duration::from_secs(600);

/// Where the window waits while it is not needed. It has to be a shown window:
/// a hidden one stops painting, the page's transitions never finish, and the
/// dialogs the script is waiting for never open.
const OFFSCREEN: PhysicalPosition<i32> = PhysicalPosition { x: -20000, y: -20000 };

/// On top of [`overlay::BROWSER_ARGS`]: keep the page running at full speed
/// while it is parked off screen, where Chromium would otherwise count it as
/// covered and throttle it.
const KEEP_AWAKE_ARGS: &str = "--disable-backgrounding-occluded-windows --disable-renderer-backgrounding";
/// Chromium takes one `--disable-features` list, so this one is appended to
/// the list in [`overlay::BROWSER_ARGS`] rather than passed beside it.
const KEEP_AWAKE_FEATURE: &str = "CalculateNativeWinOcclusion";

/// Left over from the previous login, these would let the portal short-cut
/// this one. Gamania's own cookies are deliberately not on the list — they are
/// what makes it remember the device.
const STALE_COOKIE_URLS: &[&str] = crate::beanfun::SESSION_COOKIE_URLS;

/// Where the finished login leaves its cookies.
const HARVEST_URLS: &[&str] = STALE_COOKIE_URLS;

/// beanfun's login host — the one the window starts on, and the one the
/// GamaPass round trip comes back to.
const LOGIN_HOST: &str = crate::beanfun::LOGIN_HOST;

/// Gamania's own sign-in host: the only one the credentials are ever typed into.
const GAMANIA_HOST: &str = "accounts.gamania.com";

/// The cookie that *is* the login.
const TOKEN_COOKIE: &str = crate::beanfun::WEB_TOKEN_COOKIE;

/// A fixed label would collide: tauri only forgets a label once the old
/// window's `Destroyed` event has gone through the event loop.
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Bumped by every [`cancel`]. A login holds the value it started under (its
/// [`ticket`]) and gives up once the two differ — which is how a cancel reaches
/// a login that has not opened its window yet.
static CANCELS: AtomicU64 = AtomicU64::new(0);

/// What a login must hold from its very first step, before any network call,
/// so that a cancel during those calls is not lost.
pub fn ticket() -> u64 {
    CANCELS.load(Ordering::Relaxed)
}

/// What the script should put into Gamania's form.
pub struct Fill {
    pub account: String,
    pub password: String,
    /// An account being added rather than one already remembered here. Its
    /// password has never been checked, so the account list is passed over and
    /// the password page is what signs it in — picking the row would let any
    /// password through, and that password is about to be saved.
    pub fresh: bool,
}

/// Where the login stands, as far as the person is concerned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "stage", rename_all = "snake_case")]
pub enum Stage {
    /// The script is getting on with it; nothing to do.
    Working,
    /// Gamania sent a verification code and is waiting for it. `error` is what
    /// their page said about the last one, if it turned it down; `attempt`
    /// counts the codes typed so far, so that being turned down twice with the
    /// same words still reads as a change.
    Code {
        #[serde(default, rename = "sentTo")]
        sent_to: String,
        #[serde(default)]
        error: String,
        #[serde(default)]
        attempt: u32,
    },
    /// The script has let go; the window is out and the page is theirs.
    User,
}

/// How a [`wait_for_login`] ended.
pub enum Outcome {
    /// Signed in. Carries every cookie the window ended up with, the token
    /// among them — the caller writes them into its own jar.
    ///
    /// `password_checked` says Gamania itself accepted [`Fill::password`] on
    /// the way: the script submitted it and was never relieved by the user.
    /// A login through the account list, or one finished by hand, proves
    /// nothing about that password.
    ///
    /// `nickname` is what the account calls itself over there, when the script
    /// got to read it — and not at all once the user took over, since the
    /// account that ends up signed in may then be another one.
    Completed {
        token: String,
        cookies: Vec<browser::SeenCookie>,
        password_checked: bool,
        nickname: Option<String>,
    },
    /// Cancelled (see [`cancel`]), or nothing happened for [`TIMEOUT`].
    Cancelled,
}

/// Open beanfun's login page for `skey` and wait until the portal takes over
/// again with the user signed in. `on_stage` hears about every change of
/// [`Stage`]; `region` is where the window goes if it has to come out.
pub async fn wait_for_login<R: Runtime>(
    app: &AppHandle<R>,
    skey: &str,
    jar: &Arc<CookieStoreMutex>,
    fill: Fill,
    region: Region,
    ticket: u64,
    on_stage: impl Fn(&Stage),
) -> Result<Outcome, String> {
    if ticket != self::ticket() {
        return Ok(Outcome::Cancelled);
    }
    let main = app.get_webview_window("main").ok_or("找不到主視窗")?;
    let url: Url = crate::beanfun::login_index_url(skey)
        .parse()
        .map_err(|e| format!("登入頁網址錯誤：{e}"))?;
    let data_dir = data_dir(app)?;

    // An older login loses its window, without that counting as a cancel of
    // this one.
    close_windows(app);
    let label = format!("{LABEL_PREFIX}{}", NEXT_ID.fetch_add(1, Ordering::Relaxed));

    // 先開空白頁再導過去：cookie 要在第一個真正的請求之前就位，不然 beanfun 綁在
    // 這條 session 上的 nonce 對不起來。
    let blank: Url = "about:blank".parse().map_err(|e| format!("{e}"))?;
    let window = WebviewWindowBuilder::new(app, &label, WebviewUrl::External(blank))
        .decorations(false)
        .shadow(false)
        .resizable(false)
        .skip_taskbar(true)
        // ★位置不能交給 builder：tao 建視窗時，指定的位置不在任何一個螢幕上就整個
        // 丟掉、改用系統預設——無邊框視窗的預設就是螢幕左上角，使用者會看到對方的
        // 頁面憑空冒出來（2026-09-19 實機）。所以先藏著建，建好再由
        // `show_off_screen` 一步移出去並顯示——那裡說了為什麼不能拆成兩步。
        .focused(false)
        .visible(false)
        // 尺寸先照著之後要貼的那一塊：現身時版面才不會當著使用者的面重排一次。
        .inner_size(region.width, region.height)
        .owner(&main)
        .map_err(|e| e.to_string())?
        // Its own WebView2 environment, like the captcha window: one user-data
        // folder cannot host two. Reused every time — that is where Gamania's
        // memory of this device lives.
        .data_directory(data_dir)
        .additional_browser_args(&browser_args())
        .initialization_script(&init_script(&fill))
        .build()
        .map_err(|e| format!("登入視窗開不起來：{e}"))?;

    overlay::disable_tracking_prevention(&window);
    show_off_screen(&window);
    // 資料夾是重用的，上一次登入的 token 可能還在裡面；清除是盡力而為、而且是
    // 非同步的，所以先記下它，之後只認「不是這一顆」的 token。
    let stale_token = find_token(&window).map(|(token, _)| token);
    browser::seed_and_navigate(&window, jar, STALE_COOKIE_URLS, url)?;

    let started = Instant::now();
    let mut last_ask = Instant::now();
    let mut stage = Stage::Working;
    let mut password_sent = false;
    let mut nickname: Option<String> = None;
    let mut trail: Vec<String> = Vec::new();
    let mut last_place = String::new();
    let mut text_printed_for = String::new();
    let outcome = loop {
        if started.elapsed() >= TIMEOUT || ticket != self::ticket() {
            break Outcome::Cancelled;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
        let Some(window) = app.get_webview_window(&label) else {
            break Outcome::Cancelled;
        };
        if last_ask.elapsed() >= ASK_EVERY {
            if let Ok(url) = window.url() {
                print_where(&window, &url, &mut last_place, &mut text_printed_for).await;
            }
            // 兩個都是同步等主執行緒的回呼（頁面正在換的時候會等到逾時），放到
            // 阻塞用的執行緒去，別佔著 runtime 的 worker。
            let asked = {
                let (window, stale) = (window.clone(), stale_token.clone());
                tauri::async_runtime::spawn_blocking(move || {
                    (harvest(&window, stale.as_deref()), ask(&window))
                })
                .await
            };
            last_ask = Instant::now();
            let Ok((harvested, report)) = asked else { continue };
            // 先收這一輪的回報再看 token：兩個同一輪到手的時候，暱稱不該因為
            // 先跳出去而丟掉。
            for line in report.iter().flat_map(|r| &r.trail) {
                if !trail.contains(line) {
                    eprintln!("[gamapass] {line}");
                    trail.push(line.clone());
                }
            }
            password_sent |= report.as_ref().is_some_and(|r| r.sent);
            if let Some(nick) = report.as_ref().map(|r| r.nick.trim()).filter(|n| !n.is_empty()) {
                nickname = Some(nick.to_owned());
            }
            if let Some((token, cookies)) = harvested {
                // 這一輪才回報「已放手」的也算放手：回報跟 token 可能同一輪到手。
                let handed_over = stage == Stage::User
                    || report.as_ref().is_some_and(|r| r.stage == Stage::User);
                let by_script = !handed_over;
                break Outcome::Completed {
                    token,
                    cookies,
                    password_checked: password_sent && by_script,
                    nickname: nickname.filter(|_| by_script),
                };
            }
            // 放手之後就不再收回來：頁面已經交給使用者了，中途又把它藏起來只會讓
            // 他打到一半的東西憑空消失。
            if stage != Stage::User {
                if let Some(now) = report.map(|r| r.stage).filter(|now| *now != stage) {
                    if now == Stage::User {
                        overlay::place(&window, &main, region);
                        let _ = window.set_focus();
                    }
                    stage = now;
                    on_stage(&stage);
                }
            }
        }
        // 每個 tick 都貼一次，主視窗被拖動時才跟得上。
        if stage == Stage::User {
            overlay::place(&window, &main, region);
        }
    };

    // 只有「放棄」才在這裡收掉視窗。判定完成之後還有收尾要做，收尾失敗時那個
    // 畫面就是唯一的線索——先關掉等於把現場清乾淨了。成功的那條路由呼叫端關
    // （`cancel`）。
    // ★只收自己那一顆：這時候可能已經有下一次登入的視窗開著了。
    if matches!(outcome, Outcome::Cancelled) {
        if let Some(window) = app.get_webview_window(&label) {
            let _ = window.destroy();
        }
    }
    Ok(outcome)
}

/// Type the verification code into Gamania's page. Whether it was right shows
/// up as the next [`Stage`]: on with the login, or `Code` again with an error.
pub fn submit_code<R: Runtime>(app: &AppHandle<R>, code: &str) -> Result<(), String> {
    let digits: String = code.chars().filter(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return Err("請輸入驗證碼".into());
    }
    let window = app
        .webview_windows()
        .into_iter()
        .find_map(|(label, window)| label.starts_with(LABEL_PREFIX).then_some(window))
        .ok_or("登入已經結束了")?;
    window
        .eval(format!("window.__kzCode && window.__kzCode(\"{digits}\")"))
        .map_err(|e| format!("驗證碼送不進去：{e}"))
}

/// The login window's own WebView2 folder — where Gamania's memory of this
/// device lives.
fn data_dir<R: Runtime>(app: &AppHandle<R>) -> Result<std::path::PathBuf, String> {
    app.path()
        .app_local_data_dir()
        .map(|d| d.join("gamapass-webview"))
        .map_err(|e| format!("取不到資料夾：{e}"))
}

/// Make Gamania forget this device: without the folder, the next visit asks for
/// the password again instead of offering the account list.
///
/// WebView2 keeps the folder open for a moment after its window is gone, so the
/// delete is retried before giving up.
pub async fn forget_device<R: Runtime>(app: &AppHandle<R>) -> Result<(), String> {
    const TRIES: u32 = 15;
    cancel(app);
    let dir = data_dir(app)?;
    let mut last = String::new();
    for _ in 0..TRIES {
        match std::fs::remove_dir_all(&dir) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => last = e.to_string(),
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    Err(format!("清除 GamaPass 登入資料失敗，請稍後再試一次：{last}"))
}

/// Give up the login in progress, wherever it has got to — including one that
/// has not opened its window yet (see [`ticket`]).
pub fn cancel<R: Runtime>(app: &AppHandle<R>) {
    CANCELS.fetch_add(1, Ordering::Relaxed);
    close_windows(app);
}

/// Close the window of a login that is over. Not a cancel: the next login's
/// ticket stays good.
pub fn close_windows<R: Runtime>(app: &AppHandle<R>) {
    for (label, window) in app.webview_windows() {
        if label.starts_with(LABEL_PREFIX) {
            let _ = window.destroy();
        }
    }
}

/// Put the window at [`OFFSCREEN`] and show it there, in one step and without
/// handing it the keyboard.
///
/// One step, because tauri's `set_position` is only a message to the main
/// thread: showing the window right after it can come first, and the page then
/// appears in the corner of the screen. And `show()` would activate it, while
/// the main window is where the user is typing.
fn show_off_screen<R: Runtime>(window: &WebviewWindow<R>) {
    #[cfg(windows)]
    if let Ok(hwnd) = window.hwnd() {
        crate::win::show_at_without_activating(hwnd.0 as _, OFFSCREEN.x, OFFSCREEN.y);
        return;
    }
    let _ = window.set_position(OFFSCREEN);
    let _ = window.show();
}

fn browser_args() -> String {
    let shared = overlay::BROWSER_ARGS.replacen(
        "--disable-features=",
        &format!("--disable-features={KEEP_AWAKE_FEATURE},"),
        1,
    );
    format!("{shared} {KEEP_AWAKE_ARGS}")
}

/// What the script says about itself each time it is asked.
#[derive(Debug, PartialEq, Eq, Deserialize)]
struct Report {
    #[serde(flatten)]
    stage: Stage,
    /// The password has been submitted to Gamania's password page.
    #[serde(default)]
    sent: bool,
    /// The account's nickname, once the script has come across it.
    #[serde(default)]
    nick: String,
    /// What the script has seen and done so far on this origin, each thing
    /// once. Only ever printed.
    #[serde(default)]
    trail: Vec<String>,
}

/// `None` while there is nothing to hear — the page is between documents, or
/// on a host the script stays off.
fn ask<R: Runtime>(window: &WebviewWindow<R>) -> Option<Report> {
    // 順手告訴腳本「這一份我讀到了」：暱稱只在頁面離開之前讀得到，腳本會等到
    // 這個記號才按下會讓頁面離開的那顆按鈕。
    let json = browser::eval_json(
        window,
        "(() => { const r = window.__kz || null; if (r) window.__kzHeard = r.nick || \"\"; return r; })()",
    )?;
    serde_json::from_str::<Option<Report>>(&json).ok().flatten()
}

/// Print where the window has got to, for the dev console: the script stays
/// silent on hosts it does not run on, so this is the only trace of where an
/// unfamiliar flow went. Query and fragment are left out — they can carry
/// tokens.
///
/// On a host that is neither the script's nor beanfun's own, the page's text
/// is printed once as well: that is where a redesign shows up as an error
/// page nobody sees. beanfun's own pages are skipped because a signed-in
/// portal shows the account unmasked.
async fn print_where<R: Runtime>(
    window: &WebviewWindow<R>,
    url: &Url,
    last_place: &mut String,
    text_printed_for: &mut String,
) {
    let host = url.host_str().unwrap_or("");
    let place = format!("{host}{}", url.path());
    if place != *last_place {
        eprintln!("[gamapass] url {place}");
        *last_place = place.clone();
    }
    let unfamiliar = host != GAMANIA_HOST && !crate::beanfun::is_site_host(host);
    if !unfamiliar || *text_printed_for == place {
        return;
    }
    let text = {
        let window = window.clone();
        tauri::async_runtime::spawn_blocking(move || {
            browser::eval_json(
                &window,
                "document.body ? document.body.innerText.replace(/\\s+/g, ' ').trim().slice(0, 400) : ''",
            )
        })
        .await
    };
    // Still loading reads as an empty string; ask again next time.
    let Ok(Some(text)) = text else { return };
    if text == "\"\"" {
        return;
    }
    eprintln!("[gamapass] {place} | text {text}");
    *text_printed_for = place;
}

/// The script the window runs on every document it loads. It runs on two hosts:
/// beanfun's login page, where it only presses the GamaPass button, and
/// Gamania's own, where the credentials go. Anywhere else it returns at once —
/// what was typed must never reach a page that merely happens to load here.
fn init_script(fill: &Fill) -> String {
    let json = |s: &str| serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into());
    // 一次掃完：分兩次 replace 的話，第二次會掃到第一次剛填進去的內容——帳號裡
    // 只要出現 `__PASSWORD__` 這串字，整段腳本就壞在語法上、而且是無聲的。
    let (account, password) = (json(&fill.account), json(&fill.password));
    AUTOFILL_JS
        .replace("__FRESH__", if fill.fresh { "true" } else { "false" })
        .replace("__LOGIN_HOST__", &json(LOGIN_HOST))
        .replace("__GAMANIA_HOST__", &json(GAMANIA_HOST))
        .split("__ACCOUNT__")
        .map(|part| part.replace("__PASSWORD__", &password))
        .collect::<Vec<_>>()
        .join(&account)
}

/// Drives Gamania's pages with what the user typed into ours.
///
/// Every tick it looks at where the page is and does the one thing that page
/// needs, so it does not matter in which order their flow arrives: the account
/// list when the device is remembered, the two-step form when it is not.
///
/// Fields are found by type and buttons by their label rather than by
/// generated class names, which change with every deploy of theirs. The few
/// selectors used are hand-written ones read out of their source
/// (`.use-gama-pass`, `.input-verification-code`, the ARIA roles).
///
/// Nothing here tries to look like a human or to get past a check. Whatever it
/// does not recognise, it reports as `user` and leaves alone.
const AUTOFILL_JS: &str = r##"(() => {
  const ON_BEANFUN = location.hostname === __LOGIN_HOST__;
  const ON_GAMANIA = location.hostname === __GAMANIA_HOST__;
  if (!ON_BEANFUN && !ON_GAMANIA) return;

  const ACC = __ACCOUNT__;
  const PW = __PASSWORD__;
  // 新增的帳號：密碼還沒被對方驗過，不走「點一下就進去」那條。
  const FRESH = __FRESH__;
  if (!ACC || !PW) return;

  // passkey 在這裡一律婉拒，等同使用者在系統的框上按取消：用它登入不會被記住，
  // 而且這顆視窗在畫面外，系統的框會憑空冒出來。開了 passkey 優先的帳號會因此
  // 走到對方的替代驗證，那一頁交給使用者。
  try {
    if (navigator.credentials) {
      const refuse = () => Promise.reject(new DOMException("declined", "NotAllowedError"));
      navigator.credentials.get = refuse;
      navigator.credentials.create = refuse;
    }
    if (window.PublicKeyCredential) {
      PublicKeyCredential.isConditionalMediationAvailable = () => Promise.resolve(false);
    }
  } catch (e) {}

  const recall = (k) => { try { return sessionStorage.getItem(k); } catch (e) { return null; } };
  const note = (k, v) => { try { sessionStorage.setItem(k, v); } catch (e) {} };

  // 走過哪些頁、做了什麼，每件事只記一次，後端讀到就印出來。對方改版或改規則
  // 時，這是唯一看得到「腳本到底走了哪條路」的地方——視窗在畫面外。
  // 不記密碼、驗證碼；帳號只記對方遮罩過的樣子。
  const trail = () => { try { return JSON.parse(recall("__kz_trail") || "[]"); } catch (e) { return []; } };
  const mark = (what) => {
    const line = location.hostname + location.pathname.replace(/\/+$/, "").toLowerCase() + " | " + what;
    const seen = trail();
    if (seen.includes(line)) return;
    seen.push(line);
    note("__kz_trail", JSON.stringify(seen.slice(-80)));
  };

  // offsetParent 對 fixed 定位的元素一律是 null，改看有沒有實際畫出來的方框。
  const visible = (el) => !!el && !el.disabled && el.getClientRects().length > 0;
  const inputs = (types) => [...document.querySelectorAll("input")].filter(
    (i) => visible(i) && types.includes((i.type || "").toLowerCase()));
  const passwordField = () => inputs(["password"])[0];
  const accountField = () => inputs(["text", "tel", "email"])[0];
  const codeBoxes = () => [...document.querySelectorAll(".input-verification-code input")].filter(visible);

  // 直接指定 value，框架的狀態不會跟著動——畫面上看得到字，它內部還當成空的，
  // 於是「下一步」一直是停用的，按了也沒反應。execCommand 走的是真正的輸入路徑，
  // 事件跟使用者打字時長得一樣；不支援時再退回指定 value 並自己發事件。
  const fill = (el, value) => {
    el.focus();
    el.select && el.select();
    let ok = false;
    try { ok = document.execCommand("insertText", false, value); } catch (e) {}
    if (!ok || el.value !== value) {
      const setter = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(el), "value");
      if (setter && setter.set) setter.set.call(el, value);
      else el.value = value;
      el.dispatchEvent(new Event("input", { bubbles: true }));
    }
    el.dispatchEvent(new Event("change", { bubbles: true }));
    // 對方可能會重排格式（去空白、補國碼），所以只看有沒有收下，不比對全文。
    return el.value !== "";
  };

  // 停用中的按鈕點了也沒用，而且它停用通常代表「欄位的值它還沒收到」——那時候
  // 該做的是重填，不是一直點。這些頁面用 class 表示停用，不是 disabled 屬性。
  const disabled = (el) => {
    for (let n = el; n && n !== document.body; n = n.parentElement) {
      if (n.disabled || n.getAttribute("aria-disabled") === "true") return true;
      if (/(^|\s)(is-)?disabled(\s|$)/i.test(n.className || "")) return true;
    }
    return false;
  };

  // 有些元件聽的是按下去那一刻（pointerdown／mousedown），只送 click 不會動。
  const press = (el) => {
    const opts = { bubbles: true, cancelable: true, view: window };
    try { el.dispatchEvent(new PointerEvent("pointerdown", opts)); } catch (e) {}
    el.dispatchEvent(new MouseEvent("mousedown", opts));
    try { el.dispatchEvent(new PointerEvent("pointerup", opts)); } catch (e) {}
    el.dispatchEvent(new MouseEvent("mouseup", opts));
    el.click();
  };

  // 兩邊的按鈕都不見得是 <button>，所以不限標籤，找「文字對得上、而且自己底下
  // 沒有更小的元素也對得上」的那一層——最貼著文字的那層。點它，事件照樣冒泡到
  // 綁著 click 的外層。`exact` 是給短標籤用的：「登入」兩個字到處都是。
  const labelled = (text, exact) => {
    const want = text.toLowerCase();
    const hit = (el) => {
      const t = (el.textContent || "").trim().toLowerCase();
      return exact ? t === want : t.includes(want);
    };
    const all = [...document.querySelectorAll("button, [role=button], a, div, span, li, label")]
      .filter((el) => visible(el) && hit(el))
      .filter((el) => ![...el.children].some(hit))
      .filter((el) => !disabled(el));
    const looksClickable = (el) =>
      el.tagName === "BUTTON" || el.tagName === "A" || el.getAttribute("role") === "button" ||
      /btn|button/i.test(el.className || "") ||
      getComputedStyle(el).cursor === "pointer";
    return all.find(looksClickable) || all[all.length - 1] || null;
  };
  // 同一顆按鈕不連按：一次沒反應多半是頁面還在忙，連按等於多送幾次請求。
  const pressOnce = (key, el, every) => {
    if (!el) return false;
    const at = Number(recall(key) || 0);
    if (at && Date.now() - at < (every || 2500)) return true;
    note(key, String(Date.now()));
    note(key + "_n", String(Number(recall(key + "_n") || 0) + 1));
    mark("press " + key);
    press(el);
    return true;
  };
  // 按了幾次。用在「按了就 return」的地方：按不動的按鈕會讓那個 return 每一輪都
  // 發生，後面的卡住檢查永遠輪不到，所以要自己數、到頂就放手。
  const presses = (key) => Number(recall(key + "_n") || 0);

  // 現身之後使用者看得到這一行，所以直接告訴他為什麼輪到他。
  const say = (text) => {
    let tag = document.getElementById("__kz_tag");
    if (!tag) {
      if (!document.body) return;
      tag = document.createElement("div");
      tag.id = "__kz_tag";
      tag.setAttribute("style",
        "position:fixed;left:0;right:0;top:0;z-index:2147483000;padding:6px 10px;" +
        "background:#182132;color:#86b8ff;font:12px/1.5 system-ui,sans-serif;" +
        "text-align:center;pointer-events:none");
      document.body.appendChild(tag);
    }
    if (tag.textContent !== text) tag.textContent = text;
  };

  const report = (stage, extra) => {
    window.__kz = Object.assign(
      { stage, sent: !!recall("__kz_sent"), nick: recall("__kz_nick") || "", trail: trail() }, extra || {});
  };
  report("working");

  // 放手：之後這一頁是使用者的。passkey 的推銷照樣替他婉拒——那是唯一一個
  // 按錯了就回不來的地方。
  let handedOver = false;
  const handOver = (why) => { handedOver = true; mark("hand over: " + why); tidy(); say(why); report("user"); };

  // 選帳號那一頁交給使用者時，只留帳號清單：他是來點自己選的那個帳號的，「使用
  // 其他帳號登入」與頁尾的條款在這裡只會讓他走岔。只在放手的時候藏——在那之前
  // 腳本自己還要按那顆按鈕（新增帳號、過期的帳號都從它走）。用樣式表而不是改
  // 元素：對方的框架重畫時，改在元素上的東西會被洗掉。
  const onSelectAccount = () => /\/select-account$/.test(location.pathname.replace(/\/+$/, ""));
  const tidy = () => {
    if (!onSelectAccount()) return;
    // 清單上沒有他要的那個帳號時，「使用其他帳號登入」是唯一走得下去的路，留著。
    // 過期的那一列也一樣：點它只會再跳一次「已過期」。
    if (FRESH || recall("__kz_expired") || !rememberedRow()) return;
    if (document.getElementById("__kz_tidy")) return;
    const style = document.createElement("style");
    style.id = "__kz_tidy";
    style.textContent = "#main > .text-align-center, #footer { display: none !important; }";
    document.head.appendChild(style);
  };

  // 登入成功後對方會問要不要改用 passkey。答應了，這個帳號以後就只走 passkey，
  // 再也到不了密碼那一頁，也就再也不會被記住。
  const declinePasskey = () => {
    const keep = labelled("繼續使用密碼", true);
    if (keep) return pressOnce("__kz_keep_pw", keep);
    const later = labelled("稍後再說", true);
    if (!later) return false;
    for (let n = later.parentElement; n && n !== document.body; n = n.parentElement) {
      if (/passkey/i.test(n.textContent || "")) return pressOnce("__kz_later", later);
    }
    return false;
  };

  // 清單上的帳號是遮起來的（`+886 922 *** *93`）。把星號當成缺口：剩下的幾段
  // 依序對得上帳號的頭跟尾，就是它。手機號碼對方會換成國碼開頭。
  const forms = (() => {
    const a = ACC.trim().toLowerCase();
    const out = [a];
    if (/^09\d{8}$/.test(a)) out.push("+886" + a.slice(1));
    return out;
  })();
  const matchesMask = (shown) => {
    const mask = shown.replace(/\s+/g, "").toLowerCase();
    const parts = mask.split(/\*+/).filter(Boolean);
    if (!parts.length) return false;
    return forms.some((form) => {
      // 頭尾沒被遮住的那一端才要求貼齊。
      if (!mask.startsWith("*") && !form.startsWith(parts[0])) return false;
      if (!mask.endsWith("*") && !form.endsWith(parts[parts.length - 1])) return false;
      let from = 0;
      for (const part of parts) {
        const at = form.indexOf(part, from);
        if (at < 0) return false;
        from = at + part.length;
      }
      return true;
    });
  };
  // 這個帳號在對方那邊的暱稱，給我們的清單顯示用（手機號碼不適合當名字）。
  // 兩個來源：選帳號那一列上寫著；密碼登入之後，對方頁面自己的狀態裡也有。
  // 後者是摸對方的內部結構，摸不到就算了，下次走選帳號那條時再補上。
  // 對方的清單項目依序是：標題（遮罩帳號）、內容（暱稱）、尾巴（過期才有的
  // 「已過期」）。所以暱稱就是緊接在遮罩帳號後面的那一段字，別的都不算——沒設
  // 暱稱的帳號那一段是空的，這時寧可沒有，也不要撿別的字來當。
  const rowNickname = (row) => {
    const leaves = [...row.querySelectorAll("*")].filter((el) =>
      !el.children.length && (el.textContent || "").trim());
    const next = leaves[leaves.indexOf(maskedLeaf(row)) + 1];
    const text = next ? next.textContent.trim() : "";
    return /過期/.test(text) ? "" : text;
  };
  const profileNickname = () => {
    try {
      const app = document.getElementById("__nuxt").__vue_app__;
      const data = app.config.globalProperties.$pinia.state.value.data;
      const profile = (data.state || data).user.profile;
      return (profile.openId || profile.nickname) && typeof profile.nickname === "string"
        ? profile.nickname.trim() : "";
    } catch (e) { return ""; }
  };

  // 每一列裡寫著遮罩帳號的那個元素。要點的就是它，不是外層那一列：click 綁在
  // 哪一層是對方元件的事（讀對方原始碼：外層的 role=button 只綁了 Enter 鍵，click 在
  // 裡面的清單項目元件上——點外層什麼都不會發生），而事件只會往上冒泡
  // ——從最裡面點，不管綁在哪一層都收得到。
  const maskedLeaf = (row) => [...row.querySelectorAll("*")].find((el) =>
    !el.children.length && (el.textContent || "").includes("*") && matchesMask(el.textContent));
  const matchingRows = () =>
    [...document.querySelectorAll("#main [role=button]")].filter(visible).filter(maskedLeaf);
  const expiredRow = (row) => /已過期/.test(row.textContent || "");
  const insideAnother = (row, rows) => rows.some((other) => other !== row && other.contains(row));
  const rememberedRow = () => {
    const all = matchingRows();
    // 同一列算一次（外層跟裡層都掛著 role=button 時會被找到兩次），過期的不算
    // ——點它只會再跳一次「已過期」，而且它會讓還有效的那一列看起來像有兩個人選。
    const rows = all.filter((row) => !insideAnother(row, all) && !expiredRow(row));
    // 兩列都對得上就不猜：寧可走一次密碼，也不要登進別人的帳號。
    return rows.length === 1 ? rows[0] : null;
  };

  // 暱稱讀到了、但後端還沒來得及讀走之前，先不要按會讓頁面離開的按鈕——頁面一走
  // 暱稱就跟著沒了，清單上就只剩電話號碼。後端每次來問都會留下 `__kzHeard`；
  // 等不到也不能一直等，登入比暱稱重要。
  let nickSince = 0;
  const nickDelivered = () => {
    const nick = recall("__kz_nick");
    if (!nick || window.__kzHeard === nick) return true;
    if (!nickSince) nickSince = Date.now();
    return Date.now() - nickSince > 2500;
  };

  // 圖形驗證的框是 reCAPTCHA 自己排的（約 400×580），常被擺到畫面外；把它固定在
  // 視窗正中並等比縮到放得進去（同 captcha 視窗的做法）。
  const challenge = () => {
    const frame = document.querySelector("iframe[src*='recaptcha'][src*='bframe']");
    return frame && frame.offsetWidth && frame.offsetHeight ? frame : null;
  };
  const fitChallenge = (frame) => {
    const w = frame.offsetWidth, h = frame.offsetHeight, m = 6;
    const vw = window.innerWidth, vh = window.innerHeight;
    const k = Math.min(1, (vw - m * 2) / w, (vh - m * 2) / h);
    const set = (prop, value) => frame.style.setProperty(prop, value, "important");
    set("position", "fixed");
    set("left", Math.round((vw - w * k) / 2) + "px");
    set("top", Math.round((vh - h * k) / 2) + "px");
    set("transform", "scale(" + k + ")");
    set("transform-origin", "0 0");
  };

  // 驗證碼由我們的頁面問，問到了從這裡打進去。第一格收到整串數字時，對方的
  // 元件會自己分到四格裡。
  window.__kzCode = (code) => {
    const box = codeBoxes()[0];
    if (!box) return;
    note("__kz_code_at", String(Date.now()));
    note("__kz_code_n", String(Number(recall("__kz_code_n") || 0) + 1));
    fill(box, code);
  };
  const codeError = () => {
    const el = document.querySelector(".input-verification-code .color-red");
    return el ? (el.textContent || "").trim() : "";
  };
  const codeSentTo = () => {
    const el = [...document.querySelectorAll("#main div, #header div")].find((d) =>
      visible(d) && !d.children.length && /^\+?[\d\s*]{6,}$|@/.test((d.textContent || "").trim()));
    return el ? el.textContent.trim() : "";
  };

  // 同一頁待太久就是卡住了：可能是密碼錯、可能是沒見過的畫面。
  let where = "", since = Date.now();
  const stuck = (key, limit) => {
    if (key !== where) { where = key; since = Date.now(); }
    return Date.now() - since > limit;
  };

  setInterval(() => {
    const frame = ON_GAMANIA && challenge();
    if (frame) fitChallenge(frame);
    if (ON_GAMANIA && declinePasskey()) return;
    if (handedOver) {
      // 那份樣式只屬於選帳號頁；使用者從那裡走到別頁（點了過期的帳號會回登入頁）
      // 就拿掉，別頁的同名區塊不該跟著消失。
      const tidied = document.getElementById("__kz_tidy");
      if (tidied && !onSelectAccount()) tidied.remove();
      return;
    }
    if (frame) return handOver("請完成圖形驗證");

    const path = location.pathname.replace(/\/+$/, "").toLowerCase();
    mark("page");

    // beanfun 的登入頁：按下它自己的「使用 gamapass」，讓它用自己的 session 去
    // 要跳轉網址。我們代打的話，回程的 nonce 會對不起來。
    if (ON_BEANFUN) {
      if (path !== "/login/index") {
        // 登完繞回來會經過這個網域；停在這裡不走，就是 beanfun 不收這次登入。
        if (stuck("bf:" + path, 8000)) handOver("beanfun 沒有完成這次登入");
        return;
      }
      // 多按幾次等於多跟它要幾組跳轉網址，所以有上限，到頂就交給使用者。
      const tries = Number(recall("__kz_goto_n") || 0);
      const at = Number(recall("__kz_goto_at") || 0);
      if (at && Date.now() - at < 3500) return;
      if (tries >= 3) return handOver("按不動「使用 gamapass」，請你自己點");
      const go = document.querySelector(".use-gama-pass") || labelled("gamapass");
      if (go && visible(go)) {
        note("__kz_goto_at", String(Date.now()));
        note("__kz_goto_n", String(tries + 1));
        press(go);
      }
      return;
    }

    // 沒見過的裝置，對方會先跳一個框說要驗證身分，按了「前往驗證」才發驗證碼、
    // 才進到輸入那一頁。這一下替使用者按：他按下登入就是要走到那裡。
    // 這個框只會出現在送出密碼或點了帳號之後，在那之前不必每一輪都掃整頁找它。
    // 驗證碼那一頁出現過之後它也不會再來，就不再找了——找它要掃整頁。
    if ((recall("__kz_sent") || recall("__kz_row")) && !recall("__kz_code_seen")) {
      const go = labelled("前往驗證", true);
      if (go) {
        const box = [...document.querySelectorAll("[role=dialog], .el-message-box")].find(visible);
        mark("asked to verify: " + ((box || document.body).textContent || "").replace(/\s+/g, " ").trim().slice(0, 160));
      }
      if (go && presses("__kz_go_verify") >= 3) return handOver("請按「前往驗證」");
      if (pressOnce("__kz_go_verify", go, 5000)) return;
    }

    // 對方跳了一個要人按「確定」的框：密碼錯、驗證碼過期、帳號被鎖、或別的我們
    // 沒料到的話。不替使用者按掉——那些字是寫給他看的。選帳號頁的「已過期」是
    // 例外，那個我們知道怎麼接。
    const notice = [...document.querySelectorAll("[role=dialog], .el-message-box")].find(visible);
    if (notice && path !== "/login/select-account" && labelled("確定", true)) {
      mark("notice: " + (notice.textContent || "").replace(/\s+/g, " ").trim().slice(0, 160));
      return handOver("請看畫面上的訊息");
    }

    // 只在登入完成的那一頁讀：在那之前（密碼剛送出、還在等驗證碼）頁面上的個人
    // 資料可能還是上一個帳號的——資料夾是重用的。不經過這一頁的登入就不讀，下次
    // 走選帳號那條時，列上寫的那個才是準的。
    if (recall("__kz_sent") && !recall("__kz_nick") && /\/finished$/.test(path)) {
      const nick = profileNickname();
      if (nick) note("__kz_nick", nick);
    }

    // 要驗證碼：哪一頁問的都一樣處理。剛送出的那幾秒不回報，免得舊的錯誤訊息
    // 還掛在畫面上就被當成這一次的結果。
    if (codeBoxes().length) {
      note("__kz_code_seen", "1");
      mark("code asked");
      if (Date.now() - Number(recall("__kz_code_at") || 0) < 2500) return;
      return report("code", {
        sentTo: codeSentTo(), error: codeError(), attempt: Number(recall("__kz_code_n") || 0),
      });
    }
    report("working");

    if (path === "/login/select-account") {
      // 記住的那一筆過期了，對方會跳一個框說要重新登入；按掉它就回到登入頁。
      if (/已過期/.test(document.body.textContent || "")) {
        const ok = labelled("確定", true);
        if (ok) { note("__kz_expired", "1"); return void pressOnce("__kz_expired_ok", ok); }
      }
      const row = FRESH || recall("__kz_expired") ? null : rememberedRow();
      const listed = [...document.querySelectorAll("#main [role=button]")].filter(visible);
      if (listed.length) {
        const matching = matchingRows();
        mark("rows=" + listed.length + " matching=" + matching.length +
          " fresh=" + FRESH + " expired=" + !!recall("__kz_expired"));
        matching.forEach((r, i) => mark("row " + i + ": " + maskedLeaf(r).textContent.trim() +
          " expired=" + expiredRow(r) + " inside-another=" + insideAnother(r, matching) +
          " nick=" + (rowNickname(r) ? "yes" : "no")));
      }
      if (row) {
        const nick = rowNickname(row);
        if (nick) note("__kz_nick", nick);
        report("working");
        if (nickDelivered()) pressOnce("__kz_row", maskedLeaf(row), 6000);
      }
      else if (document.querySelector("#main [role=button]")) {
        pressOnce("__kz_other", labelled("使用其他帳號登入"));
      }
      if (stuck(path, 20000)) handOver("選不到帳號，請你自己點");
      return;
    }

    if (path === "/login") {
      // 先看卡住了沒：下面每一步做不成都是直接 return，輪不到後面的檢查。
      if (stuck(path, 15000)) {
        return handOver(recall("__kz_next")
          ? "這個帳號可能開了 passkey 優先：請改用驗證碼登入，之後到會員中心關掉它"
          : "這一步請你自己來");
      }
      const acc = accountField();
      if (acc && (!recall("__kz_acc") || !acc.value)) {
        if (fill(acc, ACC)) note("__kz_acc", "1");
        return;
      }
      // 沒勾這個，對方就不會記住這台裝置，下次又得從頭驗一遍。
      const keep = [...document.querySelectorAll("[role=checkbox]")].find(
        (el) => visible(el) && /保持登入/.test(el.textContent || ""));
      if (acc) mark(keep ? "keep-login box " + keep.getAttribute("aria-checked") : "keep-login box missing");
      // 不連按：狀態晚一拍才反映的話，連按會把它又切回去。
      if (keep && keep.getAttribute("aria-checked") !== "true") return void pressOnce("__kz_keep", keep, 1200);
      if (acc) pressOnce("__kz_next", labelled("下一步", true));
      return;
    }

    if (path === "/login/input-password") {
      const pw = passwordField();
      if (!recall("__kz_sent")) {
        if (pw && fill(pw, PW)) {
          const go = labelled("登入", true);
          if (go) { note("__kz_sent", "1"); mark("password sent"); press(go); }
        }
      }
      // 送出後還留在這一頁：密碼不對，或是對方有話要說。
      if (stuck(path, 10000)) handOver("登入沒有成功，請看畫面上的訊息");
      return;
    }

    // 驗證完成的那一頁不會自己走：要按「回到 <服務名稱>」，對方才把人送回
    // beanfun、token 才會發下來。服務名稱是對方填的，所以只認前面那兩個字加空白
    // （「回到會員中心」沒有空白，不會被誤按）。
    if (/\/finished$/.test(path)) {
      const back = [...document.querySelectorAll("button, [role=button]")].find((el) =>
        visible(el) && !disabled(el) && (el.textContent || "").trim().startsWith("回到 "));
      if (nickDelivered()) pressOnce("__kz_back", back, 5000);
      if (stuck(path, 20000)) handOver("請按「回到」那顆按鈕");
      return;
    }

    // 其餘的頁面（授權中轉、登入完成的過場）只是路過。停太久才是有事。
    if (stuck(path, 15000)) handOver("這一步請你自己來");
  }, 300);
})();"##;

/// The token, once the window has it. Everything the beanfun domains hold comes
/// back with it: the session those cookies belong to is the one that just
/// signed in, and our own requests have to look like it from here on.
///
/// `stale` is the token the reused folder already held when this login began;
/// it is not this login's, however long it lingers.
fn harvest<R: Runtime>(
    window: &WebviewWindow<R>,
    stale: Option<&str>,
) -> Option<(String, Vec<browser::SeenCookie>)> {
    // 讀 cookie 是同步等一個跑在主執行緒的回呼；還沒成功時多半在第一個網址就
    // 問完了（token 通常在 portal 上），成功的那一次才把每個網址都讀一遍。
    let (token, first) = find_token(window)?;
    if stale == Some(token.as_str()) {
        return None;
    }

    let mut all = first;
    for url in HARVEST_URLS {
        let Ok(cookies) = browser::read_cookies(window, url) else { continue };
        // 同一顆 cookie 會在好幾個網址底下都被列出來（掛在 beanfun 網域本身的那些）；
        // 同名但住在不同網域的則是不同的 cookie，兩顆都要。
        for cookie in cookies {
            let known = all.iter().any(|c| (&c.name, &c.domain, &c.path) == (&cookie.name, &cookie.domain, &cookie.path));
            if !known {
                all.push(cookie);
            }
        }
    }
    Some((token, all))
}

/// The first token found among [`HARVEST_URLS`], with the cookies of the URL
/// it was found under.
fn find_token<R: Runtime>(window: &WebviewWindow<R>) -> Option<(String, Vec<browser::SeenCookie>)> {
    HARVEST_URLS.iter().find_map(|url| read_token(window, url))
}

/// The token among the cookies of `url`, and those cookies.
fn read_token<R: Runtime>(
    window: &WebviewWindow<R>,
    url: &str,
) -> Option<(String, Vec<browser::SeenCookie>)> {
    let cookies = browser::read_cookies(window, url).ok()?;
    let token = cookies
        .iter()
        .find(|c| c.name.eq_ignore_ascii_case(TOKEN_COOKIE))
        .map(|c| c.value.clone())
        .filter(|v| !v.is_empty())?;
    Some((token, cookies))
}

#[cfg(test)]
mod tests {
    use super::{browser_args, init_script, Fill, Report, Stage};

    #[test]
    fn reads_what_the_script_reports() {
        let parse = |s: &str| serde_json::from_str::<Option<Report>>(s).unwrap();
        assert_eq!(parse("null"), None);
        assert_eq!(parse(r#"{"stage":"working"}"#), Some(Report { stage: Stage::Working, sent: false, nick: String::new(), trail: vec![] }));
        assert_eq!(
            parse(r#"{"stage":"user","sent":true,"nick":"風"}"#),
            Some(Report { stage: Stage::User, sent: true, nick: "風".into(), trail: vec![] })
        );
        assert_eq!(
            parse(r#"{"stage":"code","sent":true,"sentTo":"+886 922 313 293","error":"","attempt":1}"#),
            Some(Report {
                stage: Stage::Code { sent_to: "+886 922 313 293".into(), error: String::new(), attempt: 1 },
                sent: true,
                nick: String::new(),
                trail: vec![],
            })
        );
    }

    /// 帳號裡出現佔位字串時，第二次替換不可以掃到第一次填進去的內容。
    #[test]
    fn placeholders_in_the_account_stay_literal() {
        let js = init_script(&Fill { account: "__PASSWORD__".into(), password: "pw".into(), fresh: true });
        assert!(js.contains("const FRESH = true;"));
        assert!(js.contains(r#"const ACC = "__PASSWORD__";"#));
        assert!(js.contains(r#"const PW = "pw";"#));
    }

    /// Chromium 只認最後一個 `--disable-features`，所以只能有一個。
    #[test]
    fn keeps_a_single_feature_list() {
        let args = browser_args();
        assert_eq!(args.matches("--disable-features=").count(), 1);
        assert!(args.contains("CalculateNativeWinOcclusion,"));
    }
}
