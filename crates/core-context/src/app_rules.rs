//! Unified `app_rules` resolution in strict precedence order:
//! `Browser Domain -> Bundle/Exe ID -> App Name`.

use core_platform::ActiveWindow;
use core_voice::LlmPreset;
use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum MatchKind {
    Domain = 0,
    BundleOrExe = 1,
    AppName = 2,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AppRule {
    pub id: String,
    pub match_kind: MatchKind,
    pub pattern: String,
    pub tone: String,
    pub cleanup_level: String,
    pub custom_prompt: String,
    pub llm_preset_override: Option<LlmPreset>,
    pub llm_model_override: Option<String>,
    pub vocabulary_boost: Vec<String>,
    pub auto_enter: bool,
    pub enabled: bool,
    pub priority: i32,
}

/// Resolves the highest-precedence enabled rule matching `window`.
pub fn resolve_rule<'a>(rules: &'a [AppRule], window: &ActiveWindow) -> Option<&'a AppRule> {
    rules
        .iter()
        .filter(|rule| rule.enabled && matches_window(rule, window))
        .min_by_key(|rule| (rule.match_kind, rule.priority))
}

fn matches_window(rule: &AppRule, window: &ActiveWindow) -> bool {
    let pat = rule.pattern.trim();
    if pat.is_empty() {
        return false;
    }
    match rule.match_kind {
        MatchKind::Domain => window
            .browser_domain
            .as_deref()
            .is_some_and(|dom| dom.eq_ignore_ascii_case(pat)),
        MatchKind::BundleOrExe => window.bundle_or_exe.eq_ignore_ascii_case(pat),
        MatchKind::AppName => window.app_name.eq_ignore_ascii_case(pat),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(id: &str, match_kind: MatchKind, pattern: &str) -> AppRule {
        AppRule {
            id: id.into(),
            match_kind,
            pattern: pattern.into(),
            tone: "concise".into(),
            cleanup_level: "balanced".into(),
            custom_prompt: String::new(),
            llm_preset_override: None,
            llm_model_override: None,
            vocabulary_boost: Vec::new(),
            auto_enter: false,
            enabled: true,
            priority: 100,
        }
    }

    #[test]
    fn resolves_domain_before_bundle_before_app_name() {
        let win = ActiveWindow {
            app_name: "Google Chrome".into(),
            bundle_or_exe: "chrome.exe".into(),
            browser_domain: Some("mail.google.com".into()),
            ..ActiveWindow::default()
        };
        let rules = vec![
            rule("app", MatchKind::AppName, "Google Chrome"),
            rule("exe", MatchKind::BundleOrExe, "chrome.exe"),
            rule("dom", MatchKind::Domain, "mail.google.com"),
        ];
        assert_eq!(
            resolve_rule(&rules, &win).map(|r| r.id.as_str()),
            Some("dom")
        );
    }
}
