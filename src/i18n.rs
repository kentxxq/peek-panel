//! 应用级多语言资源与当前语言状态（rust-i18n 编译期资源，模式同 GPUI Kit）。

use std::sync::atomic::{AtomicU8, Ordering};

use crate::core::config::AppLanguage;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResolvedLanguage {
    ZhCn,
    En,
}

impl ResolvedLanguage {
    pub const fn locale_code(self) -> &'static str {
        match self {
            Self::ZhCn => "zh-CN",
            Self::En => "en",
        }
    }
}

// 0 = zh-CN, 1 = en；单元测试默认使用中文，应用启动时按配置重设。
static ACTIVE_LOCALE: AtomicU8 = AtomicU8::new(0);

pub fn active_locale_code() -> &'static str {
    match ACTIVE_LOCALE.load(Ordering::Acquire) {
        1 => "en",
        _ => "zh-CN",
    }
}

pub fn set_active(language: ResolvedLanguage) {
    ACTIVE_LOCALE.store(
        match language {
            ResolvedLanguage::ZhCn => 0,
            ResolvedLanguage::En => 1,
        },
        Ordering::Release,
    );
    rust_i18n::set_locale(language.locale_code());
}

pub fn system_language() -> ResolvedLanguage {
    match sys_locale::get_locale() {
        Some(locale) if locale.to_ascii_lowercase().starts_with("zh") => ResolvedLanguage::ZhCn,
        _ => ResolvedLanguage::En,
    }
}

pub fn resolve(language: AppLanguage) -> ResolvedLanguage {
    match language {
        AppLanguage::Auto => system_language(),
        AppLanguage::ZhCn => ResolvedLanguage::ZhCn,
        AppLanguage::En => ResolvedLanguage::En,
    }
}

#[macro_export]
macro_rules! tr {
    ($key:literal $(, $name:ident = $value:expr)* $(,)?) => {
        rust_i18n::t!(
            $key,
            locale = $crate::i18n::active_locale_code()
            $(, $name = $value)*
        )
    };
}
