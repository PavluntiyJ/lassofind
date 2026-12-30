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

/** BCP 47 to Tesseract names; the same list as in tesseract_cli.rs. */
const TESSERACT_CODES: Record<string, string> = {
  ru: "rus",
  en: "eng",
  uk: "ukr",
  be: "bel",
  de: "deu",
  fr: "fra",
  es: "spa",
  it: "ita",
  pl: "pol",
  pt: "por",
  tr: "tur",
  kk: "kaz",
  zh: "chi_sim",
  ja: "jpn",
  ko: "kor",
};

export interface InstallCommand {
  distro: string;
  command: string;
}

/** Commands that add what OCR lacks on Linux; empty when nothing can be suggested. */
export function tesseractInstallCommands(
  missing: string[],
  engineFound: boolean,
): InstallCommand[] {
  // Tags are typed by the user and end up in a shell: only plain codes pass.
  const codes = missing
    .map(primarySubtag)
    .map((tag) => TESSERACT_CODES[tag] ?? (/^[a-z]{3}$/.test(tag) ? tag : ""))
    .filter((code, i, all) => code !== "" && all.indexOf(code) === i);
  if (engineFound && codes.length === 0) return [];
  const command = (install: string, base: string, language: (code: string) => string) =>
    [install, ...(engineFound ? [] : [base]), ...codes.map(language)].join(" ");
  return [
    {
      distro: "Debian, Ubuntu",
      command: command(
        "sudo apt install",
        "tesseract-ocr",
        (code) => `tesseract-ocr-${code.replace("_", "-")}`,
      ),
    },
    {
      distro: "Fedora",
      command: command("sudo dnf install", "tesseract", (code) => `tesseract-langpack-${code}`),
    },
    {
      distro: "Arch",
      command: command("sudo pacman -S", "tesseract", (code) => `tesseract-data-${code}`),
    },
  ];
}
