//! Interface language. English and Russian texts sit side by side where they
//! are used: `tr!("Copy", "Копировать")`.

use std::sync::atomic::{AtomicBool, Ordering};

use vs_core::settings::UiLanguage;

static RUSSIAN: AtomicBool = AtomicBool::new(false);

pub(crate) fn set(language: UiLanguage) {
    RUSSIAN.store(language == UiLanguage::Ru, Ordering::Relaxed);
}

pub(crate) fn is_russian() -> bool {
    RUSSIAN.load(Ordering::Relaxed)
}

/// `format!` in the interface language: English text, Russian text, arguments.
macro_rules! tr {
    ($en:literal, $ru:literal $(, $arg:expr)* $(,)?) => {
        if crate::i18n::is_russian() {
            std::fmt::format(format_args!($ru $(, $arg)*))
        } else {
            std::fmt::format(format_args!($en $(, $arg)*))
        }
    };
}
pub(crate) use tr;
