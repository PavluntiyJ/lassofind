import { invoke } from "@tauri-apps/api/core";
import type { CaptureCapabilities, EngineSpec, HotkeySupport, Settings } from "$contracts";

export interface AppStatus {
  version: string;
  session: string;
  capture: CaptureCapabilities;
  hotkey: HotkeySupport;
  hotkeyError: string | null;
  ocrEngines: string[];
}

export const api = {
  status: () => invoke<AppStatus>("app_status"),
  engines: () => invoke<EngineSpec[]>("list_engines"),
  settings: () => invoke<Settings>("get_settings"),
  setSettings: (settings: Settings) => invoke<Settings>("set_settings", { settings }),
  triggerCapture: () => invoke<void>("trigger_capture"),
};
