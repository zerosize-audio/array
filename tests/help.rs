//! The help page names every control of every engine and modulator, with its range.

use array::dsp::mod_dag::{AGITATE, CONTROL, PEAK};
use array::dsp::spec::{Engine, Map, Spec};
use array::ui::{GUIDE, TABS, guide};

const PAGE: &str = include_str!("../docs/index.html");

/// The line of the page's table for `spec`.
fn line(spec: &Spec) -> String {
    let range = match spec.map {
        Map::Steps(names) if names.len() > 4 => {
            format!("{} to {}", names[0], names[names.len() - 1])
        }
        Map::Steps(names) => names.join(", "),
        map => format!("{} to {}", map.text(0.0), map.text(1.0)),
    };
    format!("<tr><th>{}</th><td>{range}</td>", spec.name)
}

/// The part of the page with this id.
fn section(id: &str) -> &'static str {
    let (_, rest) = PAGE
        .split_once(&format!("id=\"{id}\""))
        .unwrap_or_else(|| panic!("the page has no section {id}"));
    rest.split_once("</section>").map_or(rest, |(own, _)| own)
}

fn missing(id: &str, specs: &[Spec]) -> Vec<String> {
    let text = section(id);
    specs
        .iter()
        .map(line)
        .filter(|l| !text.contains(l))
        .map(|l| format!("{id}: {l}"))
        .collect()
}

#[test]
fn the_help_page_has_every_control() {
    let mut gaps = Vec::new();
    for engine in Engine::ALL {
        let id = engine.name().to_lowercase().replace('/', "-");
        gaps.extend(missing(&id, engine.axes()));
        gaps.extend(missing(&id, engine.knobs()));
        let most = format!("up to {} cursors", engine.max_cursors());
        if !section(&id).contains(&most) {
            gaps.push(format!("{id}: {most}"));
        }
    }
    gaps.extend(missing("macro", &CONTROL));
    gaps.extend(missing("agitate", &AGITATE));
    gaps.extend(missing("peak", &PEAK));
    assert!(
        gaps.is_empty(),
        "docs/index.html lacks:\n{}",
        gaps.join("\n")
    );
}

#[test]
fn every_help_button_leads_to_a_part_of_the_page() {
    for tab in 0..TABS.len() {
        for engine in Engine::ALL {
            let url = guide(tab, engine);
            let id = url
                .strip_prefix(GUIDE)
                .and_then(|rest| rest.strip_prefix('#'));
            let id = id.expect("an anchor in the guide");
            assert!(PAGE.contains(&format!("id=\"{id}\"")), "{url}");
        }
    }
}
