import { invoke } from "@tauri-apps/api/core";
import type {
  ActionKind,
  CaptureCapabilities,
  DrawerState,
  EngineSpec,
  HotkeySupport,
  LanguageTag,
  OverlayArm,
  OverlaySubmit,
  Settings,
} from "$contracts";

export interface AccentStatus {
  platform: string;
  accentHex: string | null;
  accentLightHex: string | null;
  supportsMica: boolean;
}

export interface AppStatus extends AccentStatus {
  version: string;
  session: string;
  capture: CaptureCapabilities;
  hotkey: HotkeySupport;
  hotkeyError: string | null;
  activeHotkey: string | null;
  ocrEngines: string[];
  ocrLanguages: LanguageTag[];
}

export const api = {
  status: () => invoke<AppStatus>("app_status"),
  /** Cheap: unlike `status`, does not probe OCR engines. */
  accent: () => invoke<AccentStatus>("accent_status"),
  availableOcrLanguages: () => invoke<LanguageTag[]>("available_ocr_languages"),
  engines: () => invoke<EngineSpec[]>("list_engines"),
  settings: () => invoke<Settings>("get_settings"),
  defaultSettings: () => invoke<Settings>("default_settings"),
  setSettings: (settings: Settings) => invoke<Settings>("set_settings", { settings }),
  triggerCapture: () => invoke<void>("trigger_capture"),
  hotkeyConfigure: () => invoke<void>("hotkey_configure"),
  hotkeyPause: () => invoke<void>("hotkey_pause"),
  hotkeyResume: () => invoke<void>("hotkey_resume"),
  copyText: (text: string) => invoke<void>("copy_text", { text }),
  openLanguageSettings: () => invoke<void>("open_language_settings"),
  overlayMounted: (label: string) => invoke<OverlayArm | null>("overlay_mounted", { label }),
  overlayReady: (epoch: number, label: string) => invoke<void>("overlay_ready", { epoch, label }),
  overlayActiveSelection: (epoch: number) => invoke<void>("overlay_active_selection", { epoch }),
  overlaySubmit: (submit: OverlaySubmit) => invoke<void>("overlay_submit", { submit }),
  overlayCancel: (epoch: number) => invoke<void>("overlay_cancel", { epoch }),
  drawerGetState: () => invoke<DrawerState>("drawer_get_state"),
  drawerSelectTab: (id: string) => invoke<void>("drawer_select_tab", { id }),
  drawerCloseTab: (id: string) => invoke<void>("drawer_close_tab", { id }),
  drawerNav: (action: "back" | "forward" | "reload") => invoke<void>("drawer_nav", { action }),
  drawerOpenExternal: (id: string) => invoke<void>("drawer_open_external", { id }),
  drawerHide: () => invoke<void>("drawer_hide"),
  drawerSetChromeHeight: (height: number) => invoke<void>("drawer_set_chrome_height", { height }),
  drawerRunAction: (action: ActionKind, captureId: number) =>
    invoke<void>("drawer_run_action", { action, captureId }),
  drawerOpenSettings: () => invoke<void>("drawer_open_settings"),
  drawerGetZoom: () => invoke<number>("drawer_get_zoom"),
  drawerSetZoom: (zoom: number) => invoke<number>("drawer_set_zoom", { zoom }),
  drawerDismissBlock: (id: string) => invoke<void>("drawer_dismiss_block", { id }),
  ocrCopy: (text: string) => invoke<void>("ocr_copy", { text }),
  ocrTranslate: (text: string) => invoke<void>("ocr_translate", { text }),
};
