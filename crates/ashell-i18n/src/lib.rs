//! Locale and unit system, Fluent catalog loading and `t!()`, for any
//! frontend.
//!
//! The localizer is per thread: `t!()` translates only on a thread that called
//! [`init_localizer`], elsewhere it finds no message.

use std::borrow::Cow;
use std::cell::RefCell;

use chrono::{Locale, Weekday};
use i18n_embed::{I18nAssets, LanguageLoader, fluent::FluentLanguageLoader};
use log::warn;
use serde::Deserialize;
use unic_langid::LanguageIdentifier;

#[doc(hidden)]
pub use i18n_embed_fl;

/// An app's Fluent catalogs: `(language tag, catalog contents)`, with an
/// `en-US` entry as the fallback. `t!()` checks its keys against the catalogs
/// that the calling crate's `i18n.toml` points to, so these must be the same.
pub type Catalogs = &'static [(&'static str, &'static str)];

const FALLBACK_LANG: &str = "en-US";
const TRANSLATION_FILE: &str = "ashell.ftl";

const FALLBACK_CHRONO: Locale = Locale::en_GB;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UnitSystem {
    Metric,
    Imperial,
}

impl UnitSystem {
    pub fn temperature_unit(self) -> TemperatureUnit {
        match self {
            Self::Metric => TemperatureUnit::Celsius,
            Self::Imperial => TemperatureUnit::Fahrenheit,
        }
    }

    pub fn temperature_symbol(self) -> &'static str {
        self.temperature_unit().symbol()
    }
}

#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TemperatureUnit {
    Celsius,
    Fahrenheit,
}

impl TemperatureUnit {
    pub fn symbol(self) -> &'static str {
        match self {
            Self::Celsius => "°C",
            Self::Fahrenheit => "°F",
        }
    }

    pub fn convert_celsius(self, celsius: i32) -> i32 {
        match self {
            Self::Celsius => celsius,
            Self::Fahrenheit => celsius_to_fahrenheit(celsius),
        }
    }
}

pub struct Localizer {
    pub chrono: Locale,
    units: UnitSystem,
    loader: FluentLanguageLoader,
}

impl Default for Localizer {
    fn default() -> Self {
        // No env reads and no catalogs: `t!()` before `init_localizer`, or on
        // another thread, finds no message.
        let loader = FluentLanguageLoader::new("ashell", en_us_langid());
        Self {
            chrono: FALLBACK_CHRONO,
            units: derive_units(FALLBACK_CHRONO),
            loader,
        }
    }
}

impl Localizer {
    pub fn resolve(language: Option<&str>, region: Option<&str>, catalogs: Catalogs) -> Self {
        let langid = resolve_language(language);
        let chrono = resolve_region(region);
        let units = resolve_units(region, chrono);
        let loader = load_loader(&langid, catalogs);
        Self {
            chrono,
            units,
            loader,
        }
    }

    pub fn units(&self) -> UnitSystem {
        self.units
    }

    pub fn loader(&self) -> &FluentLanguageLoader {
        &self.loader
    }
}

thread_local! {
    pub(crate) static LOCALIZER: RefCell<Localizer> = RefCell::new(Localizer::default());
}

pub fn init_localizer(localizer: Localizer) {
    LOCALIZER.replace(localizer);
}

pub fn use_localizer<R, F: FnOnce(&Localizer) -> R>(f: F) -> R {
    LOCALIZER.with_borrow(f)
}

pub fn chrono_locale() -> Locale {
    use_localizer(|l| l.chrono)
}

/// The calendar's first weekday in the active locale.
pub fn first_weekday() -> Weekday {
    use_localizer(|l| first_weekday_from(l.chrono))
}

/// The calendar's first weekday for `locale`, by CLDR territory.
pub fn first_weekday_from(locale: Locale) -> Weekday {
    match territory(locale).as_deref() {
        Some(
            "AG" | "BD" | "BR" | "BT" | "BW" | "CA" | "CO" | "DO" | "ET" | "GT" | "HK" | "HN"
            | "ID" | "IL" | "IN" | "IS" | "JP" | "KE" | "KH" | "KR" | "LA" | "MM" | "MT" | "MX"
            | "NI" | "NP" | "PA" | "PE" | "PH" | "PK" | "PR" | "PT" | "PY" | "SA" | "SG" | "SV"
            | "TH" | "TW" | "US" | "VE" | "WS" | "YE" | "ZA" | "ZW",
        ) => Weekday::Sun,
        Some(
            "AF" | "BH" | "DJ" | "DZ" | "EG" | "IQ" | "IR" | "JO" | "KW" | "LY" | "OM" | "QA"
            | "SD" | "SY",
        ) => Weekday::Sat,
        Some("MV") => Weekday::Fri,
        _ => Weekday::Mon,
    }
}

/// The territory in a locale name, e.g. `US` in `en_US`.
fn territory(locale: Locale) -> Option<String> {
    let name = locale.to_string();
    let (_, rest) = name.split_once('_')?;
    let country = rest.split(['@', '_']).next()?.to_string();
    (!country.is_empty() && country.len() == 2).then_some(country)
}

pub fn unit_system() -> UnitSystem {
    use_localizer(|l| l.units())
}

/// Base language subtag of the active locale (e.g. "en", "it"). Useful for
/// HTTP `Accept-Language` headers and APIs that take an ISO 639 code.
pub fn language_subtag() -> String {
    use_localizer(|l| l.loader().current_language().language.to_string())
}

#[macro_export]
macro_rules! t {
    ($($args:tt)*) => {
        $crate::use_localizer(|l| $crate::i18n_embed_fl::fl!(l.loader(), $($args)*))
    };
}

fn resolve_language(config: Option<&str>) -> LanguageIdentifier {
    env_chain(config, "LC_MESSAGES")
        .as_deref()
        .and_then(|s| normalize_to_bcp47(s).parse().ok())
        .unwrap_or_else(en_us_langid)
}

fn resolve_region(config: Option<&str>) -> Locale {
    env_chain(config, "LC_TIME")
        .as_deref()
        .and_then(chrono_locale_from_posix)
        .unwrap_or(FALLBACK_CHRONO)
}

fn chrono_locale_from_posix(s: &str) -> Option<Locale> {
    let posix = normalize_to_posix(s);
    Locale::try_from(posix.as_str()).ok().or_else(|| {
        let (base, _) = posix.split_once('@')?;
        Locale::try_from(base).ok()
    })
}

fn env_chain(config: Option<&str>, category_var: &str) -> Option<String> {
    config
        .map(str::to_owned)
        .or_else(|| env_locale("LC_ALL"))
        .or_else(|| env_locale(category_var))
        .or_else(|| env_locale("LANG"))
}

fn derive_units(c: Locale) -> UnitSystem {
    // `en_LR` omitted: not a chrono Locale variant.
    match c {
        Locale::en_US | Locale::my_MM => UnitSystem::Imperial,
        _ => UnitSystem::Metric,
    }
}

// `LC_MEASUREMENT` is independent from `LC_TIME` in glibc, so users with
// `LANG=en_US.UTF-8` + `LC_MEASUREMENT=de_DE.UTF-8` get metric without
// having to override their date-format locale. The `config` override (from
// `region` in config.toml) wins over env, mirroring `resolve_region`.
fn resolve_units(config: Option<&str>, chrono: Locale) -> UnitSystem {
    env_chain(config, "LC_MEASUREMENT")
        .as_deref()
        .map(units_from_locale_name)
        .unwrap_or_else(|| derive_units(chrono))
}

fn units_from_locale_name(s: &str) -> UnitSystem {
    let posix = normalize_to_posix(s);
    let base = posix.split_once('@').map_or(posix.as_str(), |(b, _)| b);
    match base {
        "en_US" | "en_LR" | "my_MM" => UnitSystem::Imperial,
        _ => UnitSystem::Metric,
    }
}

struct StaticCatalogs(Catalogs);

impl I18nAssets for StaticCatalogs {
    fn get_files(&self, file_path: &str) -> Vec<Cow<'_, [u8]>> {
        self.0
            .iter()
            .find(|(lang, _)| expected_path(lang) == file_path)
            .map(|(_, src)| vec![Cow::Borrowed(src.as_bytes())])
            .unwrap_or_default()
    }

    fn filenames_iter(&self) -> Box<dyn Iterator<Item = String> + '_> {
        Box::new(self.0.iter().map(|(lang, _)| expected_path(lang)))
    }
}

fn expected_path(lang: &str) -> String {
    format!("{lang}/{TRANSLATION_FILE}")
}

fn load_loader(langid: &LanguageIdentifier, catalogs: Catalogs) -> FluentLanguageLoader {
    let catalogs = StaticCatalogs(catalogs);
    let loader = FluentLanguageLoader::new("ashell", en_us_langid());
    let result = i18n_embed::select(&loader, &catalogs, std::slice::from_ref(langid));
    if !result.as_ref().is_ok_and(|s| s.contains(langid)) {
        warn!("i18n: language {langid} is not supported, using {FALLBACK_LANG}");
    }
    if result.is_err()
        && let Err(e) = loader.load_fallback_language(&catalogs)
    {
        warn!("i18n: failed to load fallback language: {e}");
    }
    loader
}

fn env_locale(var: &str) -> Option<String> {
    std::env::var(var)
        .ok()
        .filter(|s| !s.is_empty() && s != "C" && s != "POSIX")
}

fn normalize_to_bcp47(s: &str) -> String {
    let (body, variant) = split_variant(s);
    let (lang_region, _encoding) = split_encoding(body);
    let bcp = lang_region.replace('_', "-");

    let Some(script) = variant.and_then(script_subtag_for_variant) else {
        return bcp;
    };
    match bcp.split_once('-') {
        Some((lang, region)) => format!("{lang}-{script}-{region}"),
        None => format!("{bcp}-{script}"),
    }
}

fn normalize_to_posix(s: &str) -> String {
    let (body, variant) = split_variant(s);
    let (lang_region, _encoding) = split_encoding(body);
    let posix = lang_region.replace('-', "_");
    match variant {
        Some(v) => format!("{posix}@{v}"),
        None => posix,
    }
}

fn split_variant(s: &str) -> (&str, Option<&str>) {
    match s.split_once('@') {
        Some((body, variant)) => (body, Some(variant)),
        None => (s, None),
    }
}

fn split_encoding(s: &str) -> (&str, Option<&str>) {
    match s.split_once('.') {
        Some((body, enc)) => (body, Some(enc)),
        None => (s, None),
    }
}

fn script_subtag_for_variant(variant: &str) -> Option<&'static str> {
    if variant.eq_ignore_ascii_case("latin") {
        Some("Latn")
    } else if variant.eq_ignore_ascii_case("cyrillic") {
        Some("Cyrl")
    } else {
        None
    }
}

fn en_us_langid() -> LanguageIdentifier {
    FALLBACK_LANG.parse().expect("en-US is a valid langid")
}

fn celsius_to_fahrenheit(cel: i32) -> i32 {
    (cel as f64 * 9.0 / 5.0 + 32.0).round() as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sunday_first_territories() {
        for locale in [
            Locale::en_US,
            Locale::en_CA,
            Locale::ja_JP,
            Locale::ko_KR,
            Locale::zh_TW,
            Locale::zh_HK,
            Locale::en_PH,
            Locale::he_IL,
            Locale::es_MX,
            Locale::pt_BR,
            Locale::en_IN,
            Locale::en_SG,
            Locale::th_TH,
            Locale::id_ID,
            Locale::pt_PT,
            Locale::is_IS,
            Locale::en_ZA,
            Locale::es_CO,
        ] {
            assert_eq!(first_weekday_from(locale), Weekday::Sun, "{locale}");
        }
    }

    #[test]
    fn saturday_first_territories() {
        for locale in [Locale::ar_EG, Locale::fa_IR] {
            assert_eq!(first_weekday_from(locale), Weekday::Sat, "{locale}");
        }
    }

    #[test]
    fn friday_first_territories() {
        assert_eq!(first_weekday_from(Locale::dv_MV), Weekday::Fri);
    }

    #[test]
    fn monday_elsewhere() {
        for locale in [
            Locale::en_GB,
            Locale::de_DE,
            Locale::fr_FR,
            Locale::it_IT,
            Locale::en_AU,
            Locale::en_IE,
            Locale::zh_CN,
            Locale::POSIX,
        ] {
            assert_eq!(first_weekday_from(locale), Weekday::Mon, "{locale}");
        }
    }

    #[test]
    fn territory_ignores_modifiers() {
        assert_eq!(first_weekday_from(Locale::de_AT_euro), Weekday::Mon);
        assert_eq!(territory(Locale::de_AT_euro).as_deref(), Some("AT"));
        assert_eq!(territory(Locale::POSIX), None);
    }
}
