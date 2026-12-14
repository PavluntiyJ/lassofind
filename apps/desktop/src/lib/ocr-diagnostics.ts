export const WINDOWS_RU_OCR_CMD =
  "Add-WindowsCapability -Online -Name Language.OCR~~~ru-RU~0.0.1.0";

export interface OcrLanguageDiagnostics {
  installed: string[];
  matched: string[];
  missing: string[];
  russianRequested: boolean;
  russianInstalled: boolean;
  russianMissing: boolean;
}

export function primarySubtag(tag: string): string {
  return (tag.split(/[-_]/)[0] ?? "").trim().toLowerCase();
}

export function parseLanguageList(raw: string): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const part of raw.split(/[\s,;]+/)) {
    const trimmed = part.trim();
    if (!trimmed) continue;
    const key = trimmed.toLowerCase();
    if (seen.has(key)) continue;
    seen.add(key);
    out.push(trimmed);
  }
  return out;
}

export function isTagInstalled(requested: string, installed: string[]): boolean {
  const reqLower = requested.trim().toLowerCase();
  const reqPrimary = primarySubtag(requested);
  if (!reqLower) return false;
  return installed.some((inst) => {
    const instLower = inst.trim().toLowerCase();
    return instLower === reqLower || primarySubtag(inst) === reqPrimary;
  });
}

export function analyzeOcrLanguages(
  requested: string[],
  installed: string[],
): OcrLanguageDiagnostics {
  const matched: string[] = [];
  const missing: string[] = [];
  for (const tag of requested) {
    if (isTagInstalled(tag, installed)) {
      matched.push(tag);
    } else {
      missing.push(tag);
    }
  }
  const russianRequested = requested.some((t) => primarySubtag(t) === "ru");
  const russianInstalled = installed.some((t) => primarySubtag(t) === "ru");
  return {
    installed,
    matched,
    missing,
    russianRequested,
    russianInstalled,
    russianMissing: russianRequested && !russianInstalled,
  };
}
