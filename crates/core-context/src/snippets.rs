//! Dynamic snippet token expansion (`{{date}}`, `{{time}}`, `{{clipboard}}`).

use chrono::Local;

use crate::SnippetEntry;

#[derive(Debug, Clone, Default)]
pub struct SnippetVars {
    pub clipboard: Option<String>,
}

pub fn expand_snippet(text: &str, snippets: &[SnippetEntry], vars: &SnippetVars) -> Option<String> {
    let trimmed = text.trim();
    let matched = snippets
        .iter()
        .find(|s| s.trigger.eq_ignore_ascii_case(trimmed))?;

    let now = Local::now();
    let date = now.format("%Y-%m-%d").to_string();
    let time = now.format("%H:%M").to_string();
    let clip = vars.clipboard.as_deref().unwrap_or("");

    Some(
        matched
            .expansion
            .replace("{{date}}", &date)
            .replace("{{time}}", &time)
            .replace("{{clipboard}}", clip),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_dynamic_variables() {
        let snippets = vec![SnippetEntry {
            id: 1,
            trigger: "clip note".into(),
            expansion: "[{{date}} {{time}}] {{clipboard}}".into(),
        }];
        let vars = SnippetVars {
            clipboard: Some("hello world".into()),
        };
        let out = expand_snippet("Clip Note", &snippets, &vars).expect("expanded");
        assert!(out.ends_with("] hello world"));
    }
}
