//! Program texts come from Fluent catalogs in `locales/`. English is the base
//! and the fallback for every missing message.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use fluent_bundle::concurrent::FluentBundle;
use fluent_bundle::{FluentArgs, FluentResource, FluentValue};
use unic_langid::LanguageIdentifier;

const CATALOGS: &[(&str, &str)] = &[
    ("en", include_str!("../locales/en/spkfeed.ftl")),
    ("de", include_str!("../locales/de/spkfeed.ftl")),
];

struct Catalogs {
    bundles: Vec<(&'static str, FluentBundle<FluentResource>)>,
    default: AtomicUsize,
}

static CATALOG: OnceLock<Catalogs> = OnceLock::new();

fn build(default_language: &str) -> Catalogs {
    let bundles = CATALOGS
        .iter()
        .map(|(code, source)| {
            let id: LanguageIdentifier = code.parse().expect("valid language code");
            let mut bundle = FluentBundle::new_concurrent(vec![id]);
            bundle.set_use_isolating(false);
            let resource = FluentResource::try_new((*source).to_owned())
                .unwrap_or_else(|(resource, _)| resource);
            let _ = bundle.add_resource(resource);
            (*code, bundle)
        })
        .collect::<Vec<_>>();
    let default = index_of(&bundles, default_language).unwrap_or(0);
    Catalogs {
        bundles,
        default: AtomicUsize::new(default),
    }
}

fn index_of(
    bundles: &[(&'static str, FluentBundle<FluentResource>)],
    language: &str,
) -> Option<usize> {
    let primary = language
        .split(['_', '-', '.', '@'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    bundles.iter().position(|(code, _)| *code == primary)
}

/// Sets the language for log output and the command line. Later calls have no effect.
pub fn init(language: Option<&str>) {
    let language = language
        .map(str::to_owned)
        .or_else(|| std::env::var("LC_ALL").ok().filter(|v| !v.is_empty()))
        .or_else(|| std::env::var("LC_MESSAGES").ok().filter(|v| !v.is_empty()))
        .or_else(|| std::env::var("LANG").ok())
        .unwrap_or_else(|| "en".to_owned());
    let _ = CATALOG.set(build(&language));
}

/// Overrides the process language, for example from the configuration file.
pub fn set_language(language: &str) {
    let catalogs = catalogs();
    if let Some(index) = index_of(&catalogs.bundles, language) {
        catalogs.default.store(index, Ordering::Relaxed);
    }
}

fn default_index(catalogs: &Catalogs) -> usize {
    catalogs.default.load(Ordering::Relaxed)
}

fn catalogs() -> &'static Catalogs {
    CATALOG.get_or_init(|| build("en"))
}

/// Picks a catalog language from an HTTP `Accept-Language` header.
pub fn negotiate(accept_language: Option<&str>) -> &'static str {
    let catalogs = catalogs();
    let mut best: Option<(f32, usize)> = None;
    for part in accept_language.unwrap_or_default().split(',') {
        let mut pieces = part.trim().split(';');
        let tag = pieces.next().unwrap_or_default();
        let quality = pieces
            .find_map(|p| p.trim().strip_prefix("q="))
            .and_then(|q| q.parse::<f32>().ok())
            .unwrap_or(1.0);
        if let Some(index) = index_of(&catalogs.bundles, tag)
            && best.is_none_or(|(q, _)| quality > q)
        {
            best = Some((quality, index));
        }
    }
    catalogs.bundles[best.map_or(default_index(catalogs), |(_, i)| i)].0
}

/// Message `id` in `language`, falling back to English and then to the id itself.
pub fn tr_in(language: &str, id: &str, args: &[(&str, String)]) -> String {
    let catalogs = catalogs();
    let preferred =
        index_of(&catalogs.bundles, language).unwrap_or_else(|| default_index(catalogs));
    let mut fluent_args = FluentArgs::new();
    for (name, value) in args {
        fluent_args.set(*name, FluentValue::from(crate::spk::printable(value)));
    }
    for index in [preferred, 0] {
        let bundle = &catalogs.bundles[index].1;
        if let Some(pattern) = bundle.get_message(id).and_then(|m| m.value()) {
            let mut errors = Vec::new();
            return bundle
                .format_pattern(pattern, Some(&fluent_args), &mut errors)
                .into_owned();
        }
    }
    id.to_owned()
}

/// Message `id` in the process language.
pub fn tr(id: &str, args: &[(&str, String)]) -> String {
    let catalogs = catalogs();
    tr_in(catalogs.bundles[default_index(catalogs)].0, id, args)
}

/// `t!("id")` or `t!("id", name = value, ...)` formats a message in the process language.
#[macro_export]
macro_rules! t {
    ($id:expr) => {
        $crate::i18n::tr($id, &[])
    };
    ($id:expr, $($name:ident = $value:expr),+ $(,)?) => {
        $crate::i18n::tr($id, &[$((stringify!($name), $value.to_string())),+])
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_german_message_exists_in_english() {
        let english = FluentResource::try_new(CATALOGS[0].1.to_owned()).unwrap();
        let german = FluentResource::try_new(CATALOGS[1].1.to_owned()).unwrap();
        let ids = |r: &FluentResource| {
            r.entries()
                .filter_map(|e| match e {
                    fluent_syntax::ast::Entry::Message(m) => Some(m.id.name.to_owned()),
                    _ => None,
                })
                .collect::<std::collections::BTreeSet<_>>()
        };
        assert_eq!(ids(&english), ids(&german));
    }

    #[test]
    fn arguments_cannot_forge_log_lines() {
        let text = tr_in(
            "en",
            "index-file-failed",
            &[
                ("file", "a\nINFO fake\u{1b}[2J".into()),
                ("error", "x".into()),
            ],
        );
        assert!(!text.contains('\n') && !text.contains('\u{1b}'), "{text:?}");
    }

    #[test]
    fn negotiates_and_falls_back() {
        assert_eq!(negotiate(Some("de-DE,de;q=0.9,en;q=0.8")), "de");
        assert_eq!(negotiate(Some("fr-FR,en;q=0.5")), "en");
        assert_eq!(tr_in("de", "does-not-exist", &[]), "does-not-exist");
    }
}
