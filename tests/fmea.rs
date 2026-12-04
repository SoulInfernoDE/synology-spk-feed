//! Keeps the failure mode and effects analysis honest: every measure names
//! tests that exist, remaining risks are stated, and the tables are current.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::Path;

use serde::Deserialize;

#[derive(Deserialize)]
struct Fmea {
    area: Vec<Area>,
}

#[derive(Deserialize)]
struct Area {
    en: String,
    de: String,
    row: Vec<Row>,
}

#[derive(Deserialize)]
struct Row {
    id: String,
    severity: u32,
    before: [u32; 2],
    after: [u32; 2],
    tests: Vec<String>,
    en: [String; 4],
    de: [String; 4],
}

impl Row {
    fn priority(&self, [occurrence, detection]: [u32; 2]) -> u32 {
        self.severity * occurrence * detection
    }
}

/// Above this, or severe and without a test, a risk counts as remaining.
const LIMIT: u32 = 60;

fn load() -> Fmea {
    toml::from_str(include_str!("../docs/fmea.toml")).unwrap()
}

fn remaining(row: &Row) -> bool {
    row.priority(row.after) > LIMIT || row.tests.is_empty()
}

#[test]
fn rows_are_complete() {
    let mut ids = BTreeSet::new();
    for row in load().area.iter().flat_map(|a| &a.row) {
        assert!(ids.insert(row.id.clone()), "{} twice", row.id);
        for value in [row.severity].iter().chain(&row.before).chain(&row.after) {
            assert!((1..=10).contains(value), "{}: {value}", row.id);
        }
        assert!(
            row.priority(row.after) <= row.priority(row.before),
            "{} got worse",
            row.id
        );
        assert!(
            row.en.iter().chain(&row.de).all(|t| t.len() > 5),
            "{} has empty texts",
            row.id
        );
        if !row.tests.is_empty() {
            assert!(
                row.priority(row.after) <= LIMIT,
                "{} is tested but still high",
                row.id
            );
        }
    }
    assert!(ids.len() >= 25);
}

#[test]
fn every_named_test_exists() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for row in load().area.iter().flat_map(|a| &a.row) {
        for test in &row.tests {
            let (file, name) = test.split_once("::").unwrap();
            let text = ["tests", "src"]
                .iter()
                .find_map(|dir| {
                    std::fs::read_to_string(root.join(dir).join(format!("{file}.rs"))).ok()
                })
                .unwrap_or_else(|| panic!("{}: no file {file}", row.id));
            let position = text
                .find(&format!("fn {name}()"))
                .unwrap_or_else(|| panic!("{}: no test {test}", row.id));
            let before = &text[..position];
            let attribute = &before[before.rfind("#[").unwrap()..];
            assert!(
                attribute.starts_with("#[test]") || attribute.starts_with("#[tokio::test"),
                "{test} is not a test"
            );
            assert!(!attribute.contains("ignore"), "{test} is ignored");
        }
    }
}

fn table(german: bool) -> String {
    let pick = |en: &'static str, de: &'static str| if german { de } else { en };
    let mut out = String::new();
    out += pick(
        "# Failure mode and effects analysis\n\n[Deutsch](fmea.de.md)\n\n",
        "# Fehlermöglichkeits- und Einflussanalyse (FMEA)\n\n[English](fmea.md)\n\n",
    );
    out += pick(
        "Made from `fmea.toml`. S severity, O occurrence, D detection (1 good to 10 bad), RPN is their product. The numbers are estimates of the author, not measurements. Every named test exists and runs with `cargo test`.\n\n",
        "Erzeugt aus `fmea.toml`. B Bedeutung, A Auftreten, E Entdeckung (1 gut bis 10 schlecht), RPZ ist ihr Produkt. Die Zahlen sind Schätzungen des Autors, keine Messwerte. Jeder genannte Test existiert und läuft mit `cargo test`.\n\n",
    );
    let fmea = load();
    out += pick("## Remaining risks\n\n", "## Verbleibende Risiken\n\n");
    for row in fmea
        .area
        .iter()
        .flat_map(|a| &a.row)
        .filter(|r| remaining(r))
    {
        let text = if german { &row.de } else { &row.en };
        writeln!(
            out,
            "- **{}** ({} {}): {}. {}.",
            row.id,
            pick("RPN", "RPZ"),
            row.priority(row.after),
            text[0],
            text[3]
        )
        .unwrap();
    }
    for area in &fmea.area {
        writeln!(out, "\n## {}\n", if german { &area.de } else { &area.en }).unwrap();
        out += pick(
            "| | Failure | Effect | Cause | Measure | S·O·D before | after | Tests |\n",
            "| | Fehler | Folge | Ursache | Maßnahme | B·A·E vorher | nachher | Tests |\n",
        );
        out += "|---|---|---|---|---|---|---|---|\n";
        for row in &area.row {
            let [failure, effect, cause, measure] = if german { &row.de } else { &row.en };
            let show =
                |v: [u32; 2]| format!("{}·{}·{} = {}", row.severity, v[0], v[1], row.priority(v));
            let tests = row
                .tests
                .iter()
                .map(|t| format!("`{t}`"))
                .collect::<Vec<_>>()
                .join(" ");
            writeln!(
                out,
                "| {} | {failure} | {effect} | {cause} | {measure} | {} | {} | {} |",
                row.id,
                show(row.before),
                show(row.after),
                if tests.is_empty() { "–" } else { &tests }
            )
            .unwrap();
        }
    }
    out
}

#[test]
fn tables_are_current() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("docs");
    for (name, german) in [("fmea.md", false), ("fmea.de.md", true)] {
        let text = table(german);
        if std::env::var_os("FMEA_WRITE").is_some() {
            std::fs::write(root.join(name), &text).unwrap();
        }
        assert_eq!(
            std::fs::read_to_string(root.join(name)).unwrap_or_default(),
            text,
            "run FMEA_WRITE=1 cargo test --test fmea"
        );
    }
}
