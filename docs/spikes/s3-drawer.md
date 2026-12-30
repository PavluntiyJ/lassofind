# Spike S3: results drawer (Tauri 2 child webviews, WebView2)

Status: finished on Windows. Everything not observed is marked **UNVERIFIED**.
Code: `spikes/s3-drawer/` (standalone Cargo project, not a workspace member). Debug output (logs, PNG crops of the drawer only): `spikes/s3-drawer/out/` (git-ignored).

## 1. Environment

| | |
|---|---|
| OS | Windows 11 Pro (build 26300), dark theme, two 2560x1440 monitors side by side, scale 100 % on both |
| WebView2 | evergreen runtime (Chromium-based), already installed |
| Rust / Tauri | rustc 1.99, `tauri 2.11.6` + `unstable` feature (multi-webview), wry 0.55 |
| Build | debug profile, dependencies at opt-level 2 |
| Network | one residential connection in the EEA (Google showed its consent wall) |
| Test image | synthetic 720x480 logo drawn in code (black blocky "SV", red ring, blue triangle), JPEG q90, 29 KB. Built with `vs_core::image_prep::encode_for_upload` |
| vs-core API used | `EngineRegistry::bundled()`, `form_post_payload`, `inject_payload`, `render_handoff_page`, `EngineSpec::detect_block` |

Real requests were kept small and spaced out (30-60 s apart): roughly 6 uploads to Yandex, 5 to Google Lens and 6 to Bing in total, no loops.

## 2. Method

One binary, one scripted scenario per run (`s3-drawer.exe <scenario>`); each writes `out/<scenario>.log`:

| Scenario | What it does |
|---|---|
| `layout [--decorated]` | creates the drawer, 3 content webviews on a local colour server, switches tabs, resizes, closes a webview, samples memory |
| `echo` | posts the real handoff page through every transport to a local echo server that logs the request headers |
| `handoff <engine> <loopback\|scheme\|docwrite>` | real `form_post` to the engine |
| `inject <engine> [--init] [--reject-consent] [--profile name]` | real `inject_file_input` using `inject.js` |
| `nav` | `target=_blank`, `window.open`, back/forward policy test on a local page, with trusted clicks (CDP `Input.dispatchMouseEvent`) |
| `profile first\|second` | persistent / incognito / default data directories, run twice |
| `flash`, `deadlock` | first-paint sampling, sync-command deadlock check |

Observation tools: `on_navigation` / `on_page_load` / `on_document_title_changed` log (URL chain, block-marker classification with `detect_block`); JS results via WebView2 `ExecuteScript` (`webview2-com`, Windows only) because Tauri's `eval` returns nothing; screenshots by `xcap` of the monitor, **cropped to the drawer rectangle before saving** (nothing else on screen is stored); memory = sum of `WorkingSet64` / `PrivateMemorySize64` over all descendant processes of the app (PowerShell). Captchas and consent walls were never solved or accepted for the user, except one "Reject all" on the Google cookie wall in a throwaway spike profile (the privacy-preserving choice); the spike profile directory was deleted afterwards.

## 3. Results

### 3.1 Q1: drawer window and multi-webview

Layout built: `WindowBuilder` (always-on-top, 480 logical px wide, work-area height, flush to the right edge of the right-most monitor) + child webviews through `Window::add_child`: `tabbar` (44 px, local `ui/index.html`, Tauri IPC `switch_tab` / `nav_action` commands) and one content webview per engine below it (`tab-<engine>`).

| Check | Result |
|---|---|
| Window creation + placement | about 25-30 ms (undecorated and decorated) |
| Tab bar webview (first webview, cold WebView2 environment) | 230 ms |
| Each further child webview in the same environment | **43-47 ms** `add_child` returns, page loaded within a few ms for a local page |
| Tab switch by `hide()` / `show()` | 5 switches: content-centre pixel was already the expected colour in the capture taken right after the call (within about 100-300 ms capture latency) and 250 ms later. No stale or white frame seen |
| Tab switch by moving inactive webviews to x = -20000 | also correct (5/5) but all webviews must be shown; offscreen webviews keep rendering. No advantage over hide/show |
| Resize 480 to 640 wide, 700 high | `Resized` event handler spawns an async task that calls `set_bounds` for all children: tab bar 640x44, content 640x656 at (0,44). Layout correct in the PNG |
| Focus | after `Webview::set_focus()` the target webview reports `document.hasFocus() == true`, the others `false`. `Window::is_focused()` was `false` because the process was started in the background (Windows foreground lock). Hotkey-launched focus **UNVERIFIED** |
| White flash | sampled the content centre every 300 ms while a deliberately slow (1.5 s) page loaded: always the window's dark background `#121212`, never white, with and without `background_color`. On a light Windows theme **UNVERIFIED** |
| Crashes | none in the scripted runs. One run (right after the deadlock experiment) started with a WebView2 environment that never initialised: `add_child` returned `Ok` but the tab bar and the content webview never loaded (0 renderer processes). Not reproduced in any later run; see risks |
| Sync-context deadlock | confirmed: a **sync** `#[tauri::command]` that calls `Window::add_child` never returned (watched for 8 s, the webview never appeared). All webview creation must run from `async` commands or `tauri::async_runtime::spawn` |

Window geometry gotchas (Windows 11):
- An undecorated window still has an invisible resize frame: inner minus outer position was `(8, 1)` px, outer size 496x1401 for a 480x1392 inner area. Setting the outer position to the work-area corner pushes the right 8 px of the webviews off the monitor (the right-most tab-bar button was clipped). The spike moves the window by the measured `inner_position - outer_position` so the inner area sits flush. Decorated: offset `(8, 31)`, and the title bar adds 31 px, so the inner height has to be reduced to fit the work area.
- Use `Monitor::work_area()`, not the monitor size, to avoid covering the taskbar.

### 3.2 Memory and timing

Debug build, WebView2 shared renderers included; numbers are totals over all descendant processes. Local colour pages unless stated.

| State | WebView2 processes | Working set | Private |
|---|---|---|---|
| Window + tab bar webview (cold environment) | 7 | 373 MB | 216 MB |
| + webview #1 loaded | 8 | 441 MB (+68) | 249 MB (+33) |
| + webview #2 loaded | 9 | 495 MB (+54) | 273 MB (+24) |
| + webview #3 loaded | 10 | 548 MB (+53) | 295 MB (+22) |
| after closing one webview | 9 | 505 MB (-43) | 283 MB (-12) |
| 1 content webview showing real results: Yandex / Lens-captcha / Bing | 8-9 | 558 / 613 / 881 MB total | 373 / 396 / 567 MB |

So the per-webview cost in one environment is about 50-55 MB working set (about 25 MB private) for a trivial page, and 60-400 MB for real result pages (Bing was the heaviest). The app process itself stays at 30-50 MB. A whole 3-engine drawer with real pages is in the order of 0.7-1.0 GB working set (**UNVERIFIED** for three real result pages open at once; only one real page at a time was measured). Closing a webview returns its renderer memory promptly (`close()` returned in under 1 ms, memory dropped within 2.5 s).

Handoff latency (submit to engine URL change), single samples: Yandex 1.2-1.7 s to `cbir_id` results; Lens 0.3 s to `search?vsrid=`; Bing 0.3-1.0 s to `/search?q=...`.

### 3.3 Q2: handoff transports (form_post)

What the engine actually receives (echo server, identical for all transports): `POST`, `Content-Type: multipart/form-data` with the `upfile` file part and the `prg` field, `Origin: null`, **no `Referer`** (the page's `<meta name="referrer" content="no-referrer">` turns the origin into `null`), `Sec-Fetch-Mode: navigate`, `Sec-Fetch-Dest: document`, `Sec-Fetch-Site: cross-site` (`same-site` only for the 127.0.0.1-to-127.0.0.1 echo). Body 29 429 bytes for the 29 KB image. The transports differ only in how the handoff page is loaded:

| Transport | Page URL | Works for the form POST | Notes |
|---|---|---|---|
| (c) one-shot loopback server (`std::net`, token path, served once) | `http://127.0.0.1:<port>/<token>` | yes | Identical to the browser mode. Back button then lands on a 404 (page consumed), no re-upload |
| (a) custom scheme `vsh` (`register_uri_scheme_protocol`) | `http://vsh.localhost/<token>` (WebView2 maps custom schemes to `http://<scheme>.localhost`) | yes | Top-level POST from this origin to https works. With `use_https_scheme(true)` (`https://vsh.localhost`) it also works, also towards an http loopback target; the flag must be chosen when the webview is created (navigating an existing http-scheme webview to the https URL fails) |
| (b) `about:blank` + `document.open(); document.write(html)` through eval | `about:blank` | yes | No listener and no scheme. The POST still has `Origin: null`. Needs the whole page (about 1.4x the image size) as one eval string; limits for 8-20 MB images **UNVERIFIED** |
| `data:` URL | `data:text/html;base64,...` | yes via `Webview::navigate` | `WebviewBuilder` rejects it unless the `webview-data-url` feature is enabled. 20 MB images in a URL **UNVERIFIED** |

Real engines (final URL after about 16 s; `blockMarkers` from `engines.json` evaluated on every navigation):

| Engine (strategy) | loopback | custom scheme | document.write |
|---|---|---|---|
| **Yandex** `form_post` (`upfile`, `prg=1`) | results: `yandex.ru/images/search?cbir_id=<id>&redircnt=...&rpt=imageview` (title "Яндекс Картинки: поиск по изображению", "similar images / sites" visible) | same | same |
| **Google Lens** `form_post` (`encoded_image`) | upload accepted (`lens.google.com/upload` to `www.google.com/search?vsrid=...`), then after 1.5 s **`google.com/sorry/index?...` reCAPTCHA** (block marker `/sorry/` hit) | same: **captcha** | `search?vsrid=...` stayed, but covered by Google's **in-page cookie dialog** ("Прежде чем перейти к Google"), URL unchanged, **no block marker fires** |
| **Bing** `form_post` (`imageBin` base64, `cbir=sbi`) | results: `www.bing.com/search?q=<caption>&bcid=...&FORM=SBIHMP` (visual search overview, visual matches), with a cookie-consent banner at the bottom (no URL marker) | same | same |

Conclusions: all three transports are equivalent from the engine's point of view; the differences between runs (Lens captcha 2 of 3, dialog 1 of 3) are not transport-related and look like Google's risk scoring of a fresh profile and repeated uploads from one IP. The one observed Bing deviation was with a spoofed mobile user agent (see 3.6). Yandex via `form_post` from a webview worked 3/3 (S2's open question about the `127.0.0.1` origin does not arise here: the engine sees `Origin: null` either way).

### 3.4 Q3: plan B, `inject_file_input` (`spikes/s3-drawer/inject.js`)

| Engine | page_url and selector from `engines.json` | Outcome |
|---|---|---|
| **Yandex** | `https://yandex.ru/images/`, `input[type=file]` | worked: the script reported `injected` 13 ms after it started (about 0.6 s after navigation), Yandex navigated to `yandex.ru/images/search?rpt=imageview&url=...avatars.mds.yandex.net...&cbir_id=...` within 0.3 s. Real results |
| **Google Lens** | `https://lens.google.com/`, `input[type=file][name=encoded_image]` | first load in a fresh profile: redirect to **`consent.google.com/m?continue=https://lens.google.com/`** (consent wall; the block marker `consent.google.` fires). After "Reject all" (stored in the persistent profile), `lens.google.com` redirects to **`www.google.com/?olud`** (Lens dialog on the Google home page), the selector matched unchanged, `injected` after 549 ms, then `lens.google.com/v3/upload?ep=gsbubb...` to `www.google.com/search?vsrid=...`: real results (an AI overview describing the synthetic image). No captcha in this profile (2 of 2 uploads) |
| **Bing** | `https://www.bing.com/images/`, `clickBefore: #sb_sbi`, `#sb_fileinput` | worked: `clicking #sb_sbi` at 187 ms, `injected #sb_fileinput` at 340-618 ms, results at `bing.com/search?q=...&FORM=SBIIRP` after 1.6-2.5 s. Both modes tested: **post-load eval** (host polls and evals once the page is loading) and **initialization script** (armed at document creation; faster by about 0.8 s). The one-shot flag correctly turned the re-run on the results page (which contains the same camera button) into `skipped` |

Initialization script versus post-load eval: both work; the init script runs on every document of the webview (including consent pages and results), so the script itself must be idempotent and refuse to act off-site (see design 5).

### 3.5 Q4: navigation policy

- `target=_blank`, `rel=noopener`, `window.open()` and a `_blank` link to another host (all with trusted clicks): **with no `on_new_window` handler they are silently swallowed**: no window, no navigation (checked via Tauri window list and OS top-level windows of the process). With a handler, the callback receives the URL for all four cases. Two policies were tested: `Deny` and log "would open in system browser" (no window, tab unchanged), and `Deny` + `webview.navigate(url)` from a spawned task (the same webview navigates, no popup, no `window.opener`). The actual launch of the system browser (`tauri-plugin-opener`) was not exercised: **UNVERIFIED**.
- Back / forward: `history.back()` / `history.forward()` through `eval` work in a child webview, and `on_navigation` fires for each history step; `Webview::url()` follows. After a form POST, going back from the results reaches the handoff URL only for the loopback transport (404, one-shot server, no re-upload); for the scheme and document.write transports `history.back()` stayed on the results page in the test (reason not investigated).
- Block detection: URL markers work for Yandex (`/showcaptcha`, not triggered), Lens (`/sorry/` fired, `consent.google.` fired) and are evaluated in `on_navigation` before the page loads. **They are not sufficient:** Google can show a cookie dialog in-page on `www.google.com/search` (no marker), Bing shows a consent banner on `/search` and, with a mobile user agent, a "One last step, verify you are human" interstitial at the *same* URL. Detection needs a DOM text probe in addition (see section 4).

### 3.6 Q5: profiles

| Setup (all in one window, four child webviews) | Result |
|---|---|
| `data_directory(<local data dir>/profiles/persist-a)` and `persist-b` | works; each creates its **own WebView2 browser process** (browser processes 1 to 2 to 3); cookies and localStorage persisted across app restarts and were isolated from each other and from the default profile |
| `incognito(true)` | works; shares the browser process of the default environment (+about 70 MB working set only); nothing persisted across restarts, nothing shared with the default profile |
| no option (default environment, `%LOCALAPPDATA%\<identifier>\EBWebView`) | works; persisted across restarts |

Cost: every extra persistent `data_directory` added about 300 MB working set (about 150 MB private) for the extra browser/GPU/utility processes. WebView2 allows different user data folders in one process (separate environments), but not different environment options for the same folder. A persistent default profile is what keeps the Google consent choice and Bing's cookies, which matters (3.4).

Mobile user agent (`WebviewBuilder::user_agent`, tested through an env var in the spike): Yandex redirected to `/images/touch/search` and the results fit 480 px perfectly (compare the desktop layout, which clips and shows a horizontal scrollbar at 480 px); Google's page is responsive and fits with the desktop UA; Bing with the mobile UA returned the human-verification interstitial (1 sample), with the desktop UA the layout scrolls horizontally but is usable.

## 4. Recommended drawer architecture

**Window.** One undecorated (or custom-chrome) `Window` `drawer`, always-on-top, 480 logical px wide, docked with the measured inner-frame compensation to the work area of the chosen monitor. The window has no webview of its own: the tab bar is a child webview `tabbar` (about 44 px, trusted Svelte UI, the only webview with IPC capability) at `(0,0)`, the engine webviews are children below it. Recompute bounds in a `WindowEvent::Resized` handler by **spawning** an async task (never block in the handler). All webview creation, `set_bounds`, `show`, `hide`, `close` only from async commands or spawned tasks.

**Webview lifecycle.** Create engine webviews lazily on first use (about 45 ms), keep them for tab switching with `hide()` / `show()` (no flash observed), `set_focus()` the shown one. Close a webview on a new search for that engine or when the drawer closes (about -50 MB each); a new search = `navigate` the existing webview (or recreate it, 45 ms). Never keep all engines alive by default on a memory budget: one real results page costs 60-400 MB.

**Handoff transport.** Prefer the **loopback one-shot server** (single implementation shared with browser mode, token plus 60 s TTL, no feature flags; verified), keep **document.write into `about:blank`** as a no-listener fallback. Custom scheme also works and could replace the listener later, but it needs a registration at builder time and its Linux behaviour is **UNVERIFIED**. The engine sees the same request in all cases (`Origin: null`, no `Referer`).

**Strategy per engine in the drawer.**
- Yandex: `form_post` (3/3) or `inject_file_input` (1/1); both fine.
- Google Lens: `inject_file_input` first (EEA flow: consent, then `www.google.com/?olud`; selector unchanged), `form_post` as fallback. In a fresh profile `form_post` hit the captcha in 2 of 3 attempts; inject worked 2 of 2 in a consented persistent profile (small samples, not proof).
- Bing: `form_post` (3/3 results), `inject_file_input` as fallback (2/2).

**Navigation policy.** Always install `on_new_window` (without it popups vanish silently): same-site as the engine and `_blank` leading to a results/detail page: `Deny` and `navigate` the same webview; anything else: `Deny` and open in the system browser. Back/forward buttons call `history.back()` / `forward()` through `eval`; hide the Back button when the history entry is the handoff URL. Open-in-browser button: `webview.url()` of the active tab.

**Block handling.** Classify twice: `detect_block(url)` in `on_navigation` (captcha / consent), and a DOM probe after `PageLoadEvent::Finished` (visible text for "Before you continue", "Прежде чем перейти", "Verify you are human", "unusual traffic"). When blocked: bring the drawer forward, show the page (the user can solve the captcha in the drawer, it is a real webview), show a banner in the tab bar, never solve anything automatically. Add this to `engines.json` as text markers; Lens `inject_file_input` should mention the `www.google.com/?olud` redirect.

**Profile policy.** One persistent shared profile (the default environment, one browser process) for all engines, so consent choices and cookies survive; an opt-in "private mode" using `incognito(true)` on each webview (cheap). Do **not** give every engine its own `data_directory` (+300 MB each). A "clear drawer data" command should clear browsing data for that shared environment.

**Layout per engine.** Add an optional per-engine `userAgent` hint: Yandex looks right at 480 px only with a mobile UA; Bing's mobile UA triggered a human-verification page, so leave it off there. Alternative: make the drawer 720+ px wide.

## 5. `inject.js` design

Source: `spikes/s3-drawer/inject.js` (candidate for `shared/handoff/inject.js`). Contract: the file is a single JS expression that evaluates to a function; the host runs `(<file>)(<InjectPayload JSON>)` either as an initialization script or as an eval after load. It never throws and returns/publishes `window.__vsInject = { state, detail, at, steps[] }` with `state` in `waiting | clicking | injected | skipped | timeout | error`.

Algorithm: (1) refuse unless the page is on one of `payload.hosts` over https (at the time of the spike: the same last two labels as `payload.pageUrl`) (the engines redirect their landing page freely: `lens.google.com` to `www.google.com/?olud`; a path check was too strict); (2) idempotent per document (`armedFor` key) and one-shot per tab session via `sessionStorage.__vs_inject_done = {key, at}` valid 120 s, so re-evaluation on the results page is a no-op (Bing's results header has the same camera button); (3) wait for DOM, then poll every 150 ms until `waitTimeoutMs`: take the `clickBefore` selectors one per tick, then the `inputSelector` (selectors are searched through open shadow roots too); (4) build a `File` from base64, put it into a `DataTransfer`, assign `input.files` (verified `files.length === 1`), dispatch bubbling, composed `input` then `change` events; (5) publish the state.

Host rules: poll `window.__vsInject` (200 ms worked) but treat **navigation to a different URL as the success signal**, because the document that held the `injected` state is usually replaced within about 100-400 ms; stop re-evaluating after the first `injected`; on `timeout` / `error` after the deadline fall back to `form_post` or the browser. Hidden inputs (`display:none`) are fine. `engines.json` selectors matched unchanged for all three engines.

## 6. Open risks

1. **Anti-bot on Google:** the same upload gave a reCAPTCHA twice and a consent dialog once. A drawer must expect blocks; persistent profile and `inject_file_input` looked better but n is tiny.
2. **Block detection by URL is incomplete** (in-page Google dialog, Bing banner and challenge at unchanged URL); DOM probes are fragile text matches.
3. **Silent WebView2 initialisation failure** seen once (all webviews stayed blank while `add_child` returned `Ok`). Needs a health check after creation (e.g. `ExecuteScript` round trip or `on_page_load` timeout) and a recreate path.
4. **Sync command deadlock** on `add_child` is easy to trigger by accident (any sync command or event callback).
5. **Memory:** 60-400 MB per real results page; hide() does not free it.
6. **Result-reading code is Windows-specific** (`ExecuteScript`, CDP clicks were test tooling only). The product must not rely on reading JS results; use navigation events and timeouts.
7. **Windows only tested at 100 % scale on two identical monitors.** Mixed DPI, moving the drawer between monitors, Windows 10 frame offsets, fullscreen games / always-on-top interplay: **UNVERIFIED**.
8. Light theme first-paint colour, keyboard shortcuts inside child webviews, drag and drop onto a drawer, text input / IME in engine pages, printing: **UNVERIFIED**.
9. Engine page changes (Lens `?olud`, Bing camera button) will break selectors; `engines.json` is the single place to patch.
10. Mobile user agent is engine-dependent (Yandex good, Bing challenge) and could be flagged as inconsistent with client hints.

## 7. Linux / WebKitGTK notes (all UNVERIFIED)

- Tauri/wry child webviews on Linux are expected to need X11 (GTK container embedding); on Wayland a drawer built from child webviews may not work. Fallback design: one `WebviewWindow` per tab, or a single content webview that is re-navigated when the tab changes (the existing architecture note already says the compositor places the drawer).
- No `ExecuteScript` result and no CDP: the host cannot poll `window.__vsInject`. Rely on `on_navigation` and timeouts; `eval` is fire-and-forget.
- Custom URI schemes and `document.write` should work in WebKitGTK; whether a top-level form POST from `vsh://` to https is allowed is unknown. Loopback is the safest transport.
- `DataTransfer` / `input.files` assignment is supported in modern WebKit; Safari-engine differences with `File` construction are not expected to matter.
- Per-webview profiles: `WebKitWebsiteDataManager` per webview (ephemeral for private mode); memory model differs (WebKitGTK shares a web process more aggressively).
- `on_new_window` support and its default behaviour for `target=_blank` on WebKitGTK: unknown.

## 8. Reproduce

```powershell
cd spikes/s3-drawer
cargo build
target\debug\s3-drawer.exe layout            # or: echo | nav | profile first | profile second | flash | deadlock
target\debug\s3-drawer.exe handoff yandex loopback    # real request; also: google_lens bing; scheme docwrite
target\debug\s3-drawer.exe inject bing --init         # real request; also: yandex, google_lens --reject-consent --profile lens
```

Set `S3_UA` to override the user agent of the content webviews and `S3_NO_BG` to skip `background_color`. The drawer appears at the right edge of the right-most monitor and the process exits by itself.
