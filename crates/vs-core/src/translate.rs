//! Translation hand-off without a backend: open the provider's web UI.

use serde::{Deserialize, Serialize};

use crate::template::percent_encode;

/// URLs longer than this fall back to clipboard + empty translator page.
/// Browsers accept far more; the providers' GET handlers do not.
pub const MAX_URL_LEN: usize = 8_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum TranslateProvider {
    #[default]
    Google,
    Yandex,
    Deepl,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TranslateAction {
    OpenUrl {
        url: String,
    },
    /// Text too long for a URL: copy it, then open the translator.
    CopyThenOpen {
        url: String,
        text: String,
    },
}

/// Builds the action for translating `text` into `target` (BCP 47 primary
/// subtag such as `ru`), auto-detecting the source language.
pub fn translate_action(provider: TranslateProvider, text: &str, target: &str) -> TranslateAction {
    let target = percent_encode(target);
    let url = match provider {
        TranslateProvider::Google => format!(
            "https://translate.google.com/?sl=auto&tl={target}&text={}&op=translate",
            percent_encode(text)
        ),
        TranslateProvider::Yandex => format!(
            "https://translate.yandex.ru/?source_lang=auto&target_lang={target}&text={}",
            percent_encode(text)
        ),
        // DeepL reads the fragment as `#src/dst/text`; a literal slash in the
        // text must be escaped as `\/` before encoding.
        TranslateProvider::Deepl => format!(
            "https://www.deepl.com/translator#auto/{target}/{}",
            percent_encode(&text.replace('/', "\\/"))
        ),
    };
    if url.len() <= MAX_URL_LEN {
        TranslateAction::OpenUrl { url }
    } else {
        TranslateAction::CopyThenOpen {
            url: empty_url(provider, &target),
            text: text.to_owned(),
        }
    }
}

fn empty_url(provider: TranslateProvider, target: &str) -> String {
    match provider {
        TranslateProvider::Google => {
            format!("https://translate.google.com/?sl=auto&tl={target}&op=translate")
        }
        TranslateProvider::Yandex => {
            format!("https://translate.yandex.ru/?source_lang=auto&target_lang={target}")
        }
        TranslateProvider::Deepl => format!("https://www.deepl.com/translator#auto/{target}/"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_text_goes_into_url() {
        let a = translate_action(TranslateProvider::Google, "Hello world", "ru");
        assert_eq!(
            a,
            TranslateAction::OpenUrl {
                url: "https://translate.google.com/?sl=auto&tl=ru&text=Hello%20world&op=translate"
                    .into()
            }
        );
        let TranslateAction::OpenUrl { url } =
            translate_action(TranslateProvider::Deepl, "a/b", "en")
        else {
            panic!("expected url");
        };
        assert!(url.ends_with("#auto/en/a%5C%2Fb"), "{url}");
    }

    #[test]
    fn long_text_falls_back_to_clipboard() {
        let text = "Ж".repeat(2_000); // 12 000 chars once encoded
        match translate_action(TranslateProvider::Yandex, &text, "en") {
            TranslateAction::CopyThenOpen { url, text: t } => {
                assert!(!url.contains("text="));
                assert_eq!(t, text);
            }
            other => panic!("unexpected {other:?}"),
        }
    }
}
