//! UI text in English, French and Spanish: the Tauri app's tables
//! (`i18n/*.json`, from `src/i18n/*.ts`), with the same keys.

use std::collections::HashMap;
use std::sync::OnceLock;

use nsh_core::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Lang {
    #[default]
    En,
    Fr,
    Es,
}

pub const LANGS: [Lang; 3] = [Lang::En, Lang::Fr, Lang::Es];

impl Lang {
    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Fr => "fr",
            Lang::Es => "es",
        }
    }

    pub fn from_code(code: &str) -> Option<Lang> {
        LANGS.into_iter().find(|l| l.code() == code)
    }

    /// Each language named in itself, so a reader finds their own in any UI language.
    pub fn name(self) -> &'static str {
        match self {
            Lang::En => "English",
            Lang::Fr => "Français",
            Lang::Es => "Español",
        }
    }
}

type Table = HashMap<String, String>;

fn tables() -> &'static [(Lang, Table); 3] {
    static T: OnceLock<[(Lang, Table); 3]> = OnceLock::new();
    T.get_or_init(|| {
        let parse = |s: &str| serde_json::from_str::<Table>(s).unwrap_or_default();
        [
            (Lang::En, parse(include_str!("i18n/en.json"))),
            (Lang::Fr, parse(include_str!("i18n/fr.json"))),
            (Lang::Es, parse(include_str!("i18n/es.json"))),
        ]
    })
}

/// The language the user picked, or None to follow the system.
fn choice() -> Signal<Option<Lang>> {
    global::<Option<Lang>>()
}

/// The system's first language we have, else English.
pub fn system() -> Lang {
    locale_settings().languages.iter().find_map(|l| Lang::from_code(l.language())).unwrap_or_default()
}

/// The language text shows in now. Reading it subscribes.
pub fn lang() -> Lang {
    choice().get().unwrap_or_else(system)
}

/// None: follow the system.
pub fn set(lang: Option<Lang>) {
    choice().set(lang);
}

pub fn chosen() -> Option<Lang> {
    choice().get()
}

/// The text of `key`, or the key itself if no table has it.
pub fn t(key: &str) -> String {
    let lang = lang();
    let find = |l: Lang| tables().iter().find(|(x, _)| *x == l).and_then(|(_, t)| t.get(key));
    find(lang).or_else(|| find(Lang::En)).cloned().unwrap_or_else(|| key.to_owned())
}

/// `t` with `{name}` placeholders filled.
pub fn tf(key: &str, vars: &[(&str, &str)]) -> String {
    let mut s = t(key);
    for (name, value) in vars {
        s = s.replace(&format!("{{{name}}}"), value);
    }
    s
}

/// A short count in the language's own style: 4.8K, 4,8 k, 4,8 mil.
pub fn compact(n: u64) -> String {
    compact_in(lang(), n)
}

fn compact_in(lang: Lang, n: u64) -> String {
    #[allow(clippy::cast_precision_loss, reason = "counts are far below 2^52")]
    let f = n as f64;
    // Rounded half up, as Intl.NumberFormat: 1 250 000 is "1.3M".
    let one = |x: f64| {
        let s = format!("{}", (x * 10.0).round() / 10.0);
        if lang == Lang::En { s } else { s.replace('.', ",") }
    };
    // A count that rounds to 1000K reads 1M, as Intl does.
    let thousands = n < 1_000_000 && (f / 100.0).round() < 10_000.0;
    match (lang, n) {
        (_, 0..1_000) => n.to_string(),
        (Lang::En, _) if thousands => format!("{}K", one(f / 1e3)),
        (Lang::En, _) => format!("{}M", one(f / 1e6)),
        (Lang::Fr, _) if thousands => format!("{}\u{a0}k", one(f / 1e3)),
        (Lang::Es, _) if thousands => format!("{}\u{a0}mil", one(f / 1e3)),
        (Lang::Fr | Lang::Es, _) => format!("{}\u{a0}M", one(f / 1e6)),
    }
}

/// "4.8K viewers", "4,8 k spectateurs".
pub fn viewers(n: u64) -> String {
    counted("viewers_one", "viewers_other", n)
}

/// "132.9K views".
pub fn views(n: u64) -> String {
    counted("views_one", "views_other", n)
}

fn counted(one_key: &str, other_key: &str, n: u64) -> String {
    let lang = lang();
    // French counts 0 and 1 as singular; English and Spanish only 1.
    let one = match lang {
        Lang::Fr => n < 2,
        Lang::En | Lang::Es => n == 1,
    };
    tf(if one { one_key } else { other_key }, &[("count", &compact_in(lang, n))])
}

/// The day of an ISO 8601 date, here: "Dec 31, 2026", "31/12/2026".
pub fn day(iso: &str) -> String {
    let format = if lang() == Lang::En { "%b %-d, %Y" } else { "%d/%m/%Y" };
    iso.parse::<jiff::Timestamp>().map_or_else(|_| String::new(), |t| t.to_zoned_datetime(jiff::tz::TimeZone::system()).strftime(format).to_string())
}

#[cfg(test)]
mod tests {
    use super::{Lang, compact_in, tables};

    #[test]
    fn every_language_has_every_key() {
        let en = &tables()[0].1;
        for (lang, t) in tables() {
            for key in en.keys() {
                assert!(t.contains_key(key), "{lang:?} misses {key}");
            }
        }
        assert!(en.len() > 60);
    }

    #[test]
    fn counts_like_intl() {
        assert_eq!(compact_in(Lang::En, 555), "555");
        assert_eq!(compact_in(Lang::En, 14_800), "14.8K");
        assert_eq!(compact_in(Lang::En, 7_000), "7K");
        assert_eq!(compact_in(Lang::En, 1_250_000), "1.3M");
        assert_eq!(compact_in(Lang::Fr, 4_800), "4,8\u{a0}k");
        assert_eq!(compact_in(Lang::Es, 4_800), "4,8\u{a0}mil");
        assert_eq!(compact_in(Lang::En, 999_949), "999.9K");
        assert_eq!(compact_in(Lang::En, 999_950), "1M");
        assert_eq!(compact_in(Lang::Fr, 999_999), "1\u{a0}M");
        assert_eq!(compact_in(Lang::Es, 999_950), "1\u{a0}M");
    }
}
