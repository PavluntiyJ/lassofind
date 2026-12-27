/*
 * inject_file_input: put an image into the engine's own <input type=file>.
 *
 * Shared inject script (shared/handoff/inject.js). The host evaluates it as an
 * expression that yields a function and calls it with an InjectPayload
 * (crates/vs-core/src/handoff.rs, camelCase). The file ends with `;`, so it is
 * assigned first; `(<contents>)(<payload>)` would be a syntax error:
 *
 *     const inject = <contents of this file>
 *     inject(<InjectPayload JSON>)
 *
 * It may be evaluated at "document created" (initialization script) or after
 * page load; both work, because it waits for the DOM itself. It returns
 * immediately (never throws); progress is published as `window.__vsInject`:
 *
 *   { state: "waiting" | "clicking" | "injected" | "skipped" | "timeout" | "error",
 *     detail: string, at: <ms since start>, steps: string[] }
 *
 * The host polls window.__vsInject (or listens for navigation to the result
 * page). The script is idempotent per document and refuses to run outside the
 * engine's own site.
 */
(payload) => {
  const start = performance.now();
  const status = window.__vsInject ?? { steps: [] };
  window.__vsInject = status;
  const set = (state, detail) => {
    status.state = state;
    status.detail = detail || "";
    status.at = Math.round(performance.now() - start);
    status.steps.push(`${status.at}ms ${state}${detail ? `: ${detail}` : ""}`);
  };

  const key = `${payload.imageBase64.length}:${payload.imageBase64.slice(-32)}`;
  if (status.armedFor === key) return status;
  status.armedFor = key;

  // One-shot per tab session: after a successful assignment the engine navigates to its
  // results page, which can contain the same selectors (Bing's camera button in the
  // results header!). The flag lives in sessionStorage (same origin, survives that
  // navigation) so a re-evaluation there is a no-op. The host may clear it to retry.
  const FLAG = "__vs_inject_done";
  try {
    const prev = JSON.parse(sessionStorage.getItem(FLAG) || "null");
    if (prev && prev.key === key && Date.now() - prev.at < 120000) {
      set("skipped", "already injected in this session");
      return status;
    }
  } catch {}

  // Safety: act only on the engine's own site (same registrable domain as pageUrl),
  // so an init script armed on a webview never fires on a third-party page. Engines
  // redirect their landing page freely (lens.google.com -> www.google.com/?olud,
  // yandex.ru/images -> .../images/touch), so a path check would be too strict. The
  // host must additionally stop calling it once it reports "injected" (a results
  // page of the same engine can contain the same selectors, e.g. Bing's camera button).
  const site = (u) => {
    try {
      return new URL(u, location.href).hostname.split(".").slice(-2).join(".");
    } catch {
      return "";
    }
  };
  if (site(location.href) !== site(payload.pageUrl)) {
    set("error", `not the engine's site: ${location.hostname}`);
    return status;
  }

  const deadline = start + (payload.waitTimeoutMs || 15000);
  const POLL_MS = 150;

  // querySelector that also pierces open shadow roots (Lens / Material UI).
  const deepQuery = (sel, root = document) => {
    const hit = root.querySelector(sel);
    if (hit) return hit;
    for (const el of root.querySelectorAll("*")) {
      if (el.shadowRoot) {
        const r = deepQuery(sel, el.shadowRoot);
        if (r) return r;
      }
    }
    return null;
  };

  const toFile = () => {
    const bin = atob(payload.imageBase64);
    const bytes = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
    return new File([bytes], payload.filename, { type: payload.mime, lastModified: Date.now() });
  };

  const assign = (input) => {
    const dt = new DataTransfer();
    dt.items.add(toFile());
    input.files = dt.files;
    if (input.files.length !== 1) throw new Error("input.files rejected the file");
    try {
      sessionStorage.setItem(FLAG, JSON.stringify({ key, at: Date.now() }));
    } catch {}
    // Frameworks listen to either; fire both, bubbling.
    input.dispatchEvent(new Event("input", { bubbles: true, composed: true }));
    input.dispatchEvent(new Event("change", { bubbles: true, composed: true }));
  };

  const clicks = [...(payload.clickBefore || [])];
  let clickedAt = 0;

  const tick = () => {
    try {
      // 1. Click-before steps (e.g. Bing's camera button), one per tick.
      if (clicks.length) {
        const el = deepQuery(clicks[0]);
        if (el) {
          set("clicking", clicks[0]);
          el.click();
          clicks.shift();
          clickedAt = performance.now();
        }
      } else if (performance.now() - clickedAt >= 0) {
        // 2. The input itself. It is usually display:none; that is fine for
        // programmatic assignment.
        const input = deepQuery(payload.inputSelector);
        if (input) {
          assign(input);
          set("injected", payload.inputSelector);
          return;
        }
      }
    } catch (e) {
      set("error", String(e?.message || e));
      return;
    }
    if (performance.now() > deadline) {
      set(
        "timeout",
        clicks.length
          ? `click target missing: ${clicks[0]}`
          : `input missing: ${payload.inputSelector}`,
      );
      return;
    }
    setTimeout(tick, POLL_MS);
  };

  set("waiting");
  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", tick, { once: true });
  } else {
    tick();
  }
  return status;
};
