//! The catalog of an Add-ons page: a list in Bate's repository on GitHub, read only when asked
//! (reading it contacts GitHub), with a search and one button on each row (`Catalog.tsx`).

use crate::addons::{self, Flow, by_line, matches};
use crate::app::App;
use crate::brand_icons::{BrandNamespace, TRADEMARK_NOTE, brand_mark};
use crate::forms;
use crate::tokens::*;
use serde_json::{Value, json};
use weft::{Cx, El};

type V = El<App>;

/// What a page keeps of its catalog: whether the person asked for it, and the stamp (what is
/// installed) the entries were read under.
#[derive(Debug, Default)]
pub struct State {
    asked: bool,
    pub stamp: String,
}

/// Where the entries of the list of `kind` are kept.
pub fn key(kind: &str) -> String {
    format!("addons:catalog:{kind}")
}

fn query_key(kind: &str) -> String {
    format!("addons:catalog:{kind}:query")
}

fn state<'a>(app: &'a mut App, kind: &str) -> &'a mut State {
    match kind {
        "connectors" => &mut app.connectors.catalog,
        "skills" => &mut app.skills.catalog,
        _ => &mut app.workplaces.catalog,
    }
}

/// Whether the person has asked for the list.
fn asked(app: &App, kind: &str) -> bool {
    match kind {
        "connectors" => app.connectors.catalog.asked,
        "skills" => app.skills.catalog.asked,
        _ => app.workplaces.catalog.asked,
    }
}

/// The list is read now.
pub fn load(app: &mut App, kind: &'static str) {
    state(app, kind).asked = true;
    app.read_now(&key(kind), "list_catalog", json!({"kind": kind}));
}

/// The entries, once they have come.
pub fn entries(app: &App, kind: &str) -> Option<Vec<Value>> {
    app.state
        .pages
        .get(&key(kind))?
        .get("catalog")?
        .as_array()
        .cloned()
}

/// Why the list could not be read, if it could not.
pub fn failure(app: &App, kind: &str) -> Option<String> {
    app.state.pages.error(&key(kind)).map(str::to_owned)
}

/// What is installed changed (here or elsewhere): the catalog says which entries are installed or
/// have an update, so a list that was read is read again.
pub fn refresh(app: &mut App, kind: &'static str, stamp: String) {
    let st = state(app, kind);
    if st.stamp == stamp {
        return;
    }
    st.stamp = stamp;
    if st.asked {
        load(app, kind);
    }
}

/// A row's button: its words, its key and what it does.
pub struct Action {
    pub label: String,
    pub run: Box<dyn Fn(&mut App)>,
}

/// The catalog as the page draws it: its heading with the button that reads it, the search, and a
/// row for each entry that matches. `lines` are the small lines of a row under its name,
/// `action` its button.
pub fn add(
    cx: &Cx,
    flow: &mut Flow,
    app: &App,
    k: &Tokens,
    (kind, empty): (&'static str, Option<&str>),
    lines: impl Fn(&Value) -> Vec<V>,
    action: impl Fn(&Value) -> Option<Action>,
) {
    let found = entries(app, kind);
    let reading = asked(app, kind) && app.state.pages.loading(&key(kind));
    let words = if found.is_some() {
        "Reload the catalog"
    } else {
        "Show the catalog"
    };
    let load_button = forms::action(
        k,
        format!("catalog-{kind}-load"),
        words,
        forms::Kind::Fill,
        true,
        !reading,
    )
    .on_press(move |app: &mut App| load(app, kind));
    addons::head(flow, k, "Catalog", vec![load_button]);
    let Some(found) = found else {
        flow.p(addons::note(
            k,
            "A list in Bate's repository on GitHub. Reading it contacts GitHub, so it waits until you ask.",
        ));
        return;
    };
    if found.is_empty() {
        flow.p(addons::note(k, empty.unwrap_or("The catalog is empty.")));
        return;
    }
    let query_key = query_key(kind);
    let query = app.forms.typed(&query_key).unwrap_or_default().to_owned();
    flow.push(
        0.0,
        0.0,
        addons::find(
            cx,
            app,
            k,
            &query_key,
            "Search the catalog",
            "Search the catalog",
        ),
    );
    let shown: Vec<&Value> = found
        .iter()
        .filter(|e| {
            matches(
                &query,
                &[
                    e["name"].as_str().unwrap_or_default(),
                    e["description"].as_str().unwrap_or_default(),
                ],
            )
        })
        .collect();
    let mut rows = Vec::new();
    for e in &shown {
        let name = e["name"].as_str().unwrap_or_default();
        let mut what = lines(e);
        what.push(addons::small(
            k,
            e["description"].as_str().unwrap_or_default(),
        ));
        if let Some(author) = e["author"].as_str() {
            what.push(addons::small(k, &by_line(author)));
        }
        let buttons = action(e)
            .map(|a| {
                let run = a.run;
                vec![
                    addons::button(k, format!("catalog-{kind}-{name}"), &a.label, &a.label)
                        .on_press(move |app: &mut App| run(app)),
                ]
            })
            .unwrap_or_default();
        let title_col = if kind == "connectors" {
            addons::what_with_icon(
                k,
                brand_mark(k, BrandNamespace::Connector, name, name),
                name,
                what,
            )
        } else {
            addons::what(k, name, what)
        };
        rows.push(addons::tile(
            k,
            format!("catalog-{kind}-row-{name}"),
            addons::tile_line(title_col, buttons),
            Vec::new(),
        ));
    }
    flow.push(SPACE_2, SPACE_2, addons::rows(rows));
    if !query.is_empty() && shown.is_empty() {
        flow.p(addons::note(k, "Nothing in the catalog matches."));
    }
    if kind == "connectors" && !shown.is_empty() {
        flow.p(addons::note(k, TRADEMARK_NOTE));
    }
}
