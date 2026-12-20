#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Language {
    SimplifiedChinese,
    English,
}

#[cfg(any(windows, test))]
fn from_ui_language(id: u16) -> Language {
    // The low ten bits of a Windows LANGID identify the primary language.
    if id & 0x03ff == 0x0004 {
        Language::SimplifiedChinese
    } else {
        Language::English
    }
}

fn system_language() -> Language {
    #[cfg(windows)]
    {
        // Current user's display language, not regional format or keyboard layout.
        from_ui_language(unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() })
    }
    #[cfg(not(windows))]
    {
        if ["LC_ALL", "LC_MESSAGES", "LANG"]
            .into_iter()
            .find_map(|key| std::env::var(key).ok().filter(|value| !value.is_empty()))
            .is_some_and(|locale| {
                locale.starts_with("zh_") || locale.starts_with("zh-") || locale == "zh"
            })
        {
            Language::SimplifiedChinese
        } else {
            Language::English
        }
    }
}

#[cfg(test)]
thread_local! {
    static TEST_LANGUAGE: std::cell::Cell<Option<Language>> = const { std::cell::Cell::new(None) };
}

pub(crate) fn chinese() -> bool {
    #[cfg(test)]
    if let Some(language) = TEST_LANGUAGE.get() {
        return language == Language::SimplifiedChinese;
    }
    static LANGUAGE: std::sync::OnceLock<Language> = std::sync::OnceLock::new();
    *LANGUAGE.get_or_init(system_language) == Language::SimplifiedChinese
}

macro_rules! tr {
    ($zh:literal, $en:literal) => {
        if $crate::i18n::chinese() { $zh } else { $en }
    };
}

macro_rules! trf {
    ($zh:literal, $en:literal $(, $arg:expr)* $(,)?) => {
        if $crate::i18n::chinese() { format!($zh $(, $arg)*) } else { format!($en $(, $arg)*) }
    };
}

#[cfg(test)]
pub(crate) fn set_test_language(chinese: bool) {
    TEST_LANGUAGE.set(Some(if chinese {
        Language::SimplifiedChinese
    } else {
        Language::English
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_language_selects_chinese_or_english_fallback() {
        for id in [0x0804, 0x0404, 0x0c04, 0x1004, 0x1404] {
            assert_eq!(from_ui_language(id), Language::SimplifiedChinese);
        }
        for id in [0x0409, 0x0809, 0x0411, 0] {
            assert_eq!(from_ui_language(id), Language::English);
        }
    }
}
