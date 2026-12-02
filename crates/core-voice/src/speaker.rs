//! Voiceprint helpers: cosine similarity and matching a new CAM++ embedding
//! against enrolled voiceprints ("rename to enroll" recognition).

/// Default cosine-similarity threshold for [`SpeakerMatcher`].
///
/// Requires cosine similarity >= 0.65 (with a >= 0.08 lead over the runner-up)
/// so ambiguous voices stay unlabelled instead of guessing the wrong person.
pub const DEFAULT_SPEAKER_MATCH_THRESHOLD: f32 = 0.65;
/// Minimum cosine-similarity margin between the best and second-best profiles.
pub const DEFAULT_SPEAKER_MATCH_MARGIN: f32 = 0.08;

/// Cosine similarity of two vectors. Returns `0.0` when the lengths differ,
/// a vector is empty or has zero norm, or the result is not finite.
pub fn cosine_similarity(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let mut dot = 0.0f64;
    let mut na = 0.0f64;
    let mut nb = 0.0f64;
    for (x, y) in a.iter().zip(b) {
        let (x, y) = (f64::from(*x), f64::from(*y));
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    if na <= 0.0 || nb <= 0.0 {
        return 0.0;
    }
    let sim = (dot / (na.sqrt() * nb.sqrt())) as f32;
    if sim.is_finite() { sim } else { 0.0 }
}

/// Result of a voiceprint match.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SpeakerMatch {
    pub profile_id: i64,
    pub similarity: f32,
}

/// Matches embeddings against enrolled voiceprints with cosine similarity and margin checks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpeakerMatcher {
    /// Minimum cosine similarity for a match (inclusive).
    pub threshold: f32,
    /// Minimum separation between best profile and second-best distinct profile.
    pub min_margin: f32,
}

impl Default for SpeakerMatcher {
    fn default() -> Self {
        Self {
            threshold: DEFAULT_SPEAKER_MATCH_THRESHOLD,
            min_margin: DEFAULT_SPEAKER_MATCH_MARGIN,
        }
    }
}

impl SpeakerMatcher {
    pub fn new(threshold: f32) -> Self {
        Self {
            threshold,
            min_margin: DEFAULT_SPEAKER_MATCH_MARGIN,
        }
    }

    pub fn with_margin(threshold: f32, min_margin: f32) -> Self {
        Self {
            threshold,
            min_margin,
        }
    }

    /// Returns the best matching enrolled profile when its max sample similarity is
    /// `>= threshold` AND leads any second-best profile by at least `min_margin`.
    pub fn best_match(
        &self,
        enrolled: &[(i64, Vec<f32>)],
        embedding: &[f32],
    ) -> Option<SpeakerMatch> {
        let mut by_profile: std::collections::HashMap<i64, f32> = std::collections::HashMap::new();
        for (id, vec) in enrolled {
            if vec.len() != embedding.len() {
                continue;
            }
            let sim = cosine_similarity(vec, embedding);
            by_profile
                .entry(*id)
                .and_modify(|best| *best = best.max(sim))
                .or_insert(sim);
        }

        let mut ranked: Vec<SpeakerMatch> = by_profile
            .into_iter()
            .map(|(profile_id, similarity)| SpeakerMatch {
                profile_id,
                similarity,
            })
            .collect();
        ranked.sort_by(|a, b| b.similarity.total_cmp(&a.similarity));

        let top = *ranked.first()?;
        if top.similarity < self.threshold {
            return None;
        }
        if let Some(second) = ranked.get(1)
            && (top.similarity - second.similarity) < self.min_margin
        {
            return None;
        }
        Some(top)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cosine_basics() {
        assert!((cosine_similarity(&[1.0, 0.0], &[2.0, 0.0]) - 1.0).abs() < 1e-6);
        assert!(cosine_similarity(&[1.0, 0.0], &[0.0, 3.0]).abs() < 1e-6);
        assert!((cosine_similarity(&[1.0, 0.0], &[-1.0, 0.0]) + 1.0).abs() < 1e-6);
        assert_eq!(cosine_similarity(&[1.0], &[1.0, 0.0]), 0.0);
        assert_eq!(cosine_similarity(&[0.0, 0.0], &[1.0, 0.0]), 0.0);
        assert_eq!(cosine_similarity(&[], &[]), 0.0);
    }

    #[test]
    fn matcher_respects_threshold_margin_and_multi_sample_profiles() {
        let enrolled = vec![
            (1i64, vec![1.0f32, 0.0, 0.0]),
            (2i64, vec![0.8f32, 0.6, 0.0]),
            (3i64, vec![0.0f32, 0.0, 1.0]),
            (4i64, vec![1.0f32, 0.0]), // wrong dimension: ignored
        ];
        let m = SpeakerMatcher::default();
        assert_eq!(m.threshold, 0.65);
        assert_eq!(m.min_margin, 0.08);

        // cos with #1 = 0.6, with #2 = 0.96 -> margin 0.36 >= 0.08 -> #2.
        let hit = m.best_match(&enrolled, &[0.6, 0.8, 0.0]).expect("match");
        assert_eq!(hit.profile_id, 2);
        assert!((hit.similarity - 0.96).abs() < 1e-5);

        // Below 0.65 threshold -> None.
        let e = [0.48f32, -0.6, 0.45];
        assert!(m.best_match(&enrolled, &e).is_none());

        // Ambiguous margin (< 0.08 separation): #1 ~ 0.80, #2 ~ 0.79 -> rejected!
        let close = vec![
            (10i64, vec![0.80f32, 0.60, 0.0]),
            (11i64, vec![0.79f32, 0.613, 0.0]),
        ];
        assert!(m.best_match(&close, &[1.0, 0.0, 0.0]).is_none());

        // Multiple samples for the SAME profile take max without fighting each other on margin!
        let multi = vec![
            (10i64, vec![0.85f32, 0.526, 0.0]),
            (10i64, vec![0.84f32, 0.542, 0.0]),
            (11i64, vec![0.0f32, 1.0, 0.0]),
        ];
        let hit_multi = m.best_match(&multi, &[1.0, 0.0, 0.0]).expect("multi");
        assert_eq!(hit_multi.profile_id, 10);

        assert!(m.best_match(&[], &[1.0, 0.0, 0.0]).is_none());
    }
}
