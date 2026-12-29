//! Tesseract OCR via the command-line binary.
//!
//! The crop is piped as PNG through stdin and results come back as TSV on
//! stdout, so nothing touches the disk.

use std::collections::BTreeMap;
use std::io::{Cursor, Read, Write};
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use image::{ImageEncoder, RgbaImage};
use vs_core::geometry::PhysicalRect;
use vs_core::platform::{
    LanguageTag, OcrEngine, OcrLine, OcrResult, OcrWord, PlatformError, PlatformResult,
};

/// Environment variable that overrides the binary location.
pub const BINARY_ENV: &str = "LASSOFIND_TESSERACT";

/// `--version` and `--list-langs` answer at once on a healthy install.
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const RECOGNIZE_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone)]
pub struct TesseractCli {
    binary: PathBuf,
}

/// BCP 47 primary subtag ↔ Tesseract traineddata name.
const LANGUAGE_MAP: &[(&str, &str)] = &[
    ("ru", "rus"),
    ("en", "eng"),
    ("uk", "ukr"),
    ("be", "bel"),
    ("de", "deu"),
    ("fr", "fra"),
    ("es", "spa"),
    ("it", "ita"),
    ("pl", "pol"),
    ("pt", "por"),
    ("tr", "tur"),
    ("kk", "kaz"),
    ("zh", "chi_sim"),
    ("ja", "jpn"),
    ("ko", "kor"),
];

fn to_tesseract(tag: &LanguageTag) -> String {
    let primary = tag
        .0
        .split(['-', '_'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    LANGUAGE_MAP
        .iter()
        .find(|(bcp, _)| *bcp == primary)
        .map_or(primary, |(_, tess)| (*tess).to_owned())
}

fn from_tesseract(code: &str) -> LanguageTag {
    LanguageTag(
        LANGUAGE_MAP
            .iter()
            .find(|(_, tess)| *tess == code)
            .map_or(code, |(bcp, _)| *bcp)
            .to_owned(),
    )
}

fn command(binary: &PathBuf) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(binary);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Runs `cmd` with `input` on stdin; kills it when `timeout` expires.
fn run(cmd: &mut Command, input: Vec<u8>, timeout: Duration) -> PlatformResult<Output> {
    let fail = |e: std::io::Error| PlatformError::Backend(format!("tesseract: {e}"));
    let deadline = Instant::now() + timeout;
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(fail)?;

    // Every pipe has its own thread, so a full one cannot block the others.
    // Killing the child closes the pipes, which ends the threads.
    if let Some(mut stdin) = child.stdin.take() {
        std::thread::spawn(move || {
            // An early exit of the child is reported by its status.
            let _ = stdin.write_all(&input);
        });
    }
    let stdout = read_in_background(child.stdout.take());
    let stderr = read_in_background(child.stderr.take());

    let status = loop {
        if let Some(status) = child.try_wait().map_err(fail)? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(PlatformError::Backend(format!(
                "tesseract did not finish in {} s",
                timeout.as_secs()
            )));
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let collect = |rx: mpsc::Receiver<std::io::Result<Vec<u8>>>| {
        rx.recv_timeout(PROBE_TIMEOUT)
            .map_err(|_| PlatformError::Backend("tesseract output unavailable".into()))?
            .map_err(fail)
    };
    Ok(Output {
        status,
        stdout: collect(stdout)?,
        stderr: collect(stderr)?,
    })
}

fn read_in_background(
    pipe: Option<impl Read + Send + 'static>,
) -> mpsc::Receiver<std::io::Result<Vec<u8>>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut out = Vec::new();
        let result = pipe.map_or(Ok(0), |mut p| p.read_to_end(&mut out));
        let _ = tx.send(result.map(|_| out));
    });
    rx
}

impl TesseractCli {
    /// Finds a working `tesseract` binary (`$LASSOFIND_TESSERACT`, then `PATH`).
    pub fn locate() -> Option<Self> {
        let binary =
            std::env::var_os(BINARY_ENV).map_or_else(|| PathBuf::from("tesseract"), PathBuf::from);
        let ok = run(command(&binary).arg("--version"), Vec::new(), PROBE_TIMEOUT)
            .is_ok_and(|out| out.status.success());
        ok.then_some(Self { binary })
    }
}

impl OcrEngine for TesseractCli {
    fn name(&self) -> &'static str {
        "tesseract-cli"
    }

    fn available_languages(&self) -> PlatformResult<Vec<LanguageTag>> {
        let out = run(
            command(&self.binary).arg("--list-langs"),
            Vec::new(),
            PROBE_TIMEOUT,
        )?;
        let text = String::from_utf8_lossy(&out.stdout);
        Ok(text
            .lines()
            .skip_while(|l| !l.starts_with("List of available languages"))
            .skip(1)
            .map(str::trim)
            .filter(|l| !l.is_empty() && *l != "osd")
            .map(from_tesseract)
            .collect())
    }

    fn recognize(&self, image: &RgbaImage, languages: &[LanguageTag]) -> PlatformResult<OcrResult> {
        let available = self.available_languages()?;
        let wanted = match_available_languages(&available, languages);
        if wanted.is_empty() {
            return Err(PlatformError::Missing(format!(
                "Tesseract language data for {:?} (install e.g. tesseract-ocr-rus)",
                languages.iter().map(|l| l.0.as_str()).collect::<Vec<_>>()
            )));
        }
        let lang_arg = wanted
            .iter()
            .map(|l| to_tesseract(l))
            .collect::<Vec<_>>()
            .join("+");

        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(Cursor::new(&mut png))
            .write_image(
                image.as_raw(),
                image.width(),
                image.height(),
                image::ExtendedColorType::Rgba8,
            )
            .map_err(|e| PlatformError::Backend(format!("png encode: {e}")))?;

        let output = run(
            command(&self.binary).args(["stdin", "stdout", "-l", &lang_arg, "--psm", "3", "tsv"]),
            png,
            RECOGNIZE_TIMEOUT,
        )?;
        if !output.status.success() {
            return Err(PlatformError::Backend(format!(
                "tesseract failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        let mut result = parse_tsv(&String::from_utf8_lossy(&output.stdout));
        result.languages = wanted.into_iter().cloned().collect();
        Ok(result)
    }
}

/// Filters `requested` tags against `available` tags using Tesseract codes.
pub(crate) fn match_available_languages<'a>(
    available: &[LanguageTag],
    requested: &'a [LanguageTag],
) -> Vec<&'a LanguageTag> {
    requested
        .iter()
        .filter(|l| {
            let want = to_tesseract(l);
            available
                .iter()
                .any(|a| to_tesseract(a) == want || *a == **l)
        })
        .collect()
}

/// Parses Tesseract TSV (level 5 rows are words) into lines.
pub(crate) fn parse_tsv(tsv: &str) -> OcrResult {
    let mut lines: BTreeMap<(u32, u32, u32, u32), OcrLine> = BTreeMap::new();
    for row in tsv.lines().skip(1) {
        let cols: Vec<&str> = row.split('\t').collect();
        if cols.len() < 12 || cols[0] != "5" {
            continue;
        }
        let text = cols[11].trim();
        if text.is_empty() {
            continue;
        }
        let num = |i: usize| cols[i].parse::<i64>().unwrap_or(0);
        let key = (num(1) as u32, num(2) as u32, num(3) as u32, num(4) as u32);
        let bbox = PhysicalRect::new(
            num(6) as i32,
            num(7) as i32,
            num(8).max(0) as u32,
            num(9).max(0) as u32,
        );
        let line = lines.entry(key).or_insert_with(|| OcrLine {
            text: String::new(),
            bbox,
            words: Vec::new(),
        });
        if !line.text.is_empty() {
            line.text.push(' ');
        }
        line.text.push_str(text);
        line.bbox = line.bbox.union(&bbox);
        line.words.push(OcrWord {
            text: text.to_owned(),
            bbox,
        });
    }
    OcrResult {
        lines: lines.into_values().collect(),
        languages: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Node stands in for the binary; the repo already requires it.
    fn node(script: &str) -> Command {
        let mut cmd = command(&PathBuf::from("node"));
        cmd.args(["-e", script]);
        cmd
    }

    #[test]
    fn run_pipes_large_input_and_output() {
        let input = vec![b'x'; 1 << 20];
        let out = run(
            &mut node("process.stdin.pipe(process.stdout)"),
            input.clone(),
            Duration::from_secs(30),
        )
        .unwrap();
        assert!(out.status.success());
        assert!(out.stdout == input);
    }

    #[test]
    fn run_kills_a_hung_process() {
        let started = Instant::now();
        let err = run(
            &mut node("setInterval(() => {}, 1000)"),
            vec![0; 1 << 20],
            Duration::from_millis(500),
        )
        .unwrap_err();
        assert!(err.to_string().contains("did not finish"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(20));
    }

    #[test]
    fn maps_languages() {
        assert_eq!(to_tesseract(&LanguageTag("ru-RU".into())), "rus");
        assert_eq!(to_tesseract(&LanguageTag("xx".into())), "xx");
        assert_eq!(from_tesseract("eng"), LanguageTag("en".into()));
    }

    #[test]
    fn matches_regional_tags_to_installed_tesseract_langs() {
        let available = vec![LanguageTag("en".into()), LanguageTag("ru".into())];
        let requested = vec![
            LanguageTag("en-US".into()),
            LanguageTag("ru-RU".into()),
            LanguageTag("ja".into()),
        ];
        let matched = match_available_languages(&available, &requested);
        assert_eq!(matched.len(), 2);
        assert_eq!(matched[0].0, "en-US");
        assert_eq!(matched[1].0, "ru-RU");
    }

    #[test]
    fn parses_tsv_into_lines() {
        let tsv = "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\n\
            1\t1\t0\t0\t0\t0\t0\t0\t200\t100\t-1\t\n\
            5\t1\t1\t1\t1\t1\t10\t10\t40\t12\t96.1\tПривет\n\
            5\t1\t1\t1\t1\t2\t60\t11\t30\t12\t95.0\tмир\n\
            5\t1\t1\t1\t2\t1\t10\t30\t50\t12\t91.0\tsecond\n\
            5\t1\t1\t1\t2\t2\t70\t30\t5\t12\t10.0\t \n";
        let r = parse_tsv(tsv);
        assert_eq!(r.text(), "Привет мир\nsecond");
        assert_eq!(r.lines[0].words.len(), 2);
        assert_eq!(r.lines[0].bbox, PhysicalRect::new(10, 10, 80, 13));
    }
}
