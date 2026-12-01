//! Voiceprint helpers: cosine similarity and matching a new CAM++ embedding
//! against enrolled voiceprints ("rename to enroll" recognition).

/// Default cosine-similarity threshold for [`SpeakerMatcher`].
///
/// 0.55 is a conservative starting value for L2-normalised CAM++ embeddings
/// (`3dspeaker_speech_campplus_sv_en_voxceleb_16k`): a false "this is Anna"
/// costs more than an unknown speaker label. It is NOT calibrated on Moustache
/// meeting audio yet. Tune it with real recordings.
pub const DEFAULT_SPEAKER_MATCH_THRESHOLD: f32 = 0.55;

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

/// Matches embeddings against enrolled voiceprints with cosine similarity.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpeakerMatcher {
    /// Minimum cosine similarity for a match (inclusive).
    pub threshold: f32,
}

impl Default for SpeakerMatcher {
    fn default() -> Self {
        Self {
            threshold: DEFAULT_SPEAKER_MATCH_THRESHOLD,
        }
    }
}

impl SpeakerMatcher {
    pub fn new(threshold: f32) -> Self {
        Self { threshold }
    }

    /// Returns the enrolled profile with the highest similarity, when that
    /// similarity is at or above the threshold. Voiceprints with a different
    /// dimension never match.
    pub fn best_match(
        &self,
        enrolled: &[(i64, Vec<f32>)],
        embedding: &[f32],
    ) -> Option<SpeakerMatch> {
        enrolled
            .iter()
            .filter(|(_, v)| v.len() == embedding.len())
            .map(|(id, v)| SpeakerMatch {
                profile_id: *id,
                similarity: cosine_similarity(v, embedding),
            })
            .filter(|m| m.similarity >= self.threshold)
            .max_by(|a, b| a.similarity.total_cmp(&b.similarity))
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
    fn matcher_respects_threshold_and_picks_best() {
        let enrolled = vec![
            (1i64, vec![1.0f32, 0.0, 0.0]),
            (2i64, vec![0.8f32, 0.6, 0.0]),
            (3i64, vec![0.0f32, 0.0, 1.0]),
            (4i64, vec![1.0f32, 0.0]), // wrong dimension: ignored
        ];
        let m = SpeakerMatcher::default();
        assert_eq!(m.threshold, 0.55);

        // cos with #1 = 0.6, with #2 = 0.96 -> #2.
        let hit = m.best_match(&enrolled, &[0.6, 0.8, 0.0]).expect("match");
        assert_eq!(hit.profile_id, 2);
        assert!((hit.similarity - 0.96).abs() < 1e-5);

        // cos with #1 ~0.539, #2 ~0.027, #3 ~0.505 -> nothing at or above 0.55.
        let e = [0.48f32, -0.6, 0.45];
        assert!(m.best_match(&enrolled, &e).is_none());
        // A lower threshold accepts the best one (#1).
        let low = SpeakerMatcher::new(0.45)
            .best_match(&enrolled, &e)
            .expect("match");
        assert_eq!(low.profile_id, 1);
        assert!((low.similarity - 0.539).abs() < 1e-3);

        assert!(m.best_match(&[], &[1.0, 0.0, 0.0]).is_none());
    }
}
