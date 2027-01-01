//! The model chip's list (`models.ts`).

/// The thinking efforts a model may be given, in the order the chip offers them.
pub const EFFORTS: [&str; 4] = ["minimal", "low", "medium", "high"];

/// What the list shows for what is typed in its search box.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Choices {
    /// The models that contain what is typed.
    pub models: Vec<String>,
    /// What is typed, as one more row: when the service lists none, any name may be right.
    pub typed: Option<String>,
}

/// The rows for `query`: the models that contain it, whatever the case. `listed` is what the
/// service offers; when it offers none, the models other bots use (`seen`) are suggested and the
/// typed name is one more row, unless it is one already. The bot's own model (`current`) is always
/// among the candidates.
pub fn choices(listed: &[String], seen: &[String], current: &str, query: &str) -> Choices {
    let free = listed.is_empty();
    let mut all: Vec<&str> = Vec::new();
    let from = if free { seen } else { listed };
    for m in from
        .iter()
        .map(String::as_str)
        .chain((!current.is_empty()).then_some(current))
    {
        if !all.contains(&m) {
            all.push(m);
        }
    }
    let q = query.trim();
    let lower = q.to_lowercase();
    let models: Vec<String> = all
        .iter()
        .filter(|m| m.to_lowercase().contains(&lower))
        .map(|m| (*m).to_owned())
        .collect();
    let typed = (free && !q.is_empty() && !all.contains(&q)).then(|| q.to_owned());
    Choices { models, typed }
}
