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

#[cfg(test)]
mod tests {
    use super::*;

    fn v(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn the_search_keeps_the_listed_models_that_contain_what_is_typed_whatever_the_case() {
        let c = choices(
            &v(&["gpt-6.2-sol", "gpt-6.2-astra", "other"]),
            &[],
            "",
            "AST",
        );
        assert_eq!(c.models, ["gpt-6.2-astra"]);
        assert_eq!(c.typed, None);
        assert_eq!(choices(&v(&["a", "b"]), &[], "", "").models, ["a", "b"]);
    }

    #[test]
    fn a_model_the_service_does_not_list_stays_while_it_is_the_bots() {
        assert_eq!(choices(&v(&["a"]), &[], "mine", "").models, ["a", "mine"]);
    }

    #[test]
    fn a_typed_name_is_not_a_row_when_the_service_lists_models() {
        assert_eq!(choices(&v(&["a"]), &[], "", "zzz").typed, None);
    }

    #[test]
    fn with_no_list_the_typed_name_is_a_row_of_its_own_unless_it_is_already_one() {
        let c = choices(&[], &v(&["x-1", "y"]), "", " x ");
        assert_eq!((c.models, c.typed), (v(&["x-1"]), Some("x".to_owned())));
        let c = choices(&[], &v(&["x-1"]), "", "x-1");
        assert_eq!((c.models, c.typed), (v(&["x-1"]), None));
        assert_eq!(choices(&[], &[], "", ""), Choices::default());
    }
}
