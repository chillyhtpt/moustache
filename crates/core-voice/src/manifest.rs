//! Verified upstream ONNX model manifest with pinned release tags, byte
//! sizes, SHA-256 checksums, and 3 strict RAM residency tiers.
//!
//! Moonshine v2 is intentionally excluded.

use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "kebab-case")]
pub enum ModelId {
    SileroVadV6,
    SmartTurnV3_2,
    ParakeetTdtV3Int8,
    WhisperLargeV3TurboInt8,
    CampPlusSpeakerId,
    PyannoteSegmentation3Int8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ResidencyTier {
    /// Tier A: Loaded during active session; optionally evicted on long idle.
    SessionHot,
    /// Tier B: Loaded only when needed (e.g. non-European language) and evicted via TTL.
    OnDemandTtl,
    /// Tier C: Loaded strictly during active meetings / post-call diarization and evicted via TTL.
    MeetingOnlyTtl,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModelArtifact {
    pub filename: &'static str,
    pub url: &'static str,
    pub size_bytes: u64,
    pub sha256: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModelSpec {
    pub id: ModelId,
    pub display_name: &'static str,
    pub upstream_repo: &'static str,
    pub tier: ResidencyTier,
    pub artifacts: &'static [ModelArtifact],
}

const SILERO_ARTIFACTS: &[ModelArtifact] = &[ModelArtifact {
    filename: "silero_vad.onnx",
    url: "https://github.com/snakers4/silero-vad/raw/v6.3/src/silero_vad/data/silero_vad.onnx",
    size_bytes: 2_204_103,
    sha256: "f6f4407b41e05e277e7f5cfd9b9ae957b1dfe763c6076a934734c0b448e09b31",
}];

const SMART_TURN_ARTIFACTS: &[ModelArtifact] = &[ModelArtifact {
    filename: "smart-turn-v3.2-cpu.onnx",
    url: "https://huggingface.co/pipecat-ai/smart-turn-v3/resolve/main/smart-turn-v3.2-cpu.onnx",
    size_bytes: 8_679_182,
    sha256: "2bb026316b14a660486a75b1733cd3fbab8c2fd0314dc9af7be49f8cca967e4f",
}];

const PARAKEET_ARTIFACTS: &[ModelArtifact] = &[
    ModelArtifact {
        filename: "encoder.int8.onnx",
        url: "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8/resolve/main/encoder.int8.onnx",
        size_bytes: 652_282_294,
        sha256: "1afbe69c1ffdabee94755f42e4daf1d93549131a3da11356bda84fcef0f2c479",
    },
    ModelArtifact {
        filename: "decoder.int8.onnx",
        url: "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8/resolve/main/decoder.int8.onnx",
        size_bytes: 11_845_274,
        sha256: "0222a86147299d4dee90edf95b6d13827edb42ad8b7c9cf0b2582f030937c0b5",
    },
    ModelArtifact {
        filename: "joiner.int8.onnx",
        url: "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8/resolve/main/joiner.int8.onnx",
        size_bytes: 6_355_277,
        sha256: "cbd02f3696e9944970111fb439d9c3fd365a80374565f13f2b9c7007d253fc98",
    },
    ModelArtifact {
        filename: "tokens.txt",
        url: "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8/resolve/main/tokens.txt",
        size_bytes: 93_939,
        sha256: "d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d",
    },
];

const WHISPER_TURBO_ARTIFACTS: &[ModelArtifact] = &[
    ModelArtifact {
        filename: "turbo-encoder.int8.onnx",
        url: "https://huggingface.co/csukuangfj/sherpa-onnx-whisper-turbo/resolve/main/turbo-encoder.int8.onnx",
        size_bytes: 674_716_297,
        sha256: "b02dcdf54f348741e93fe732b67d933c8dcb6735655f710640143081db38878b",
    },
    ModelArtifact {
        filename: "turbo-decoder.int8.onnx",
        url: "https://huggingface.co/csukuangfj/sherpa-onnx-whisper-turbo/resolve/main/turbo-decoder.int8.onnx",
        size_bytes: 361_080_764,
        sha256: "20accd02388482eb3a46bd615631adfdc85e1eb2c7db9ea3f02a40ffe6b81547",
    },
    ModelArtifact {
        filename: "turbo-tokens.txt",
        url: "https://huggingface.co/csukuangfj/sherpa-onnx-whisper-turbo/resolve/main/turbo-tokens.txt",
        size_bytes: 816_730,
        sha256: "b34b360dbb493e781e479794586d661700670d65564001f23024971d1f2fa126",
    },
];

const CAMPPLUS_ARTIFACTS: &[ModelArtifact] = &[ModelArtifact {
    filename: "3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx",
    url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-recongition-models/3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx",
    size_bytes: 29_596_979,
    sha256: "98daf9bcf1c8abf3db374fec4c27a5eda7c58705bb3f180d057b085a72a88bb5",
}];

const PYANNOTE_SEG_ARTIFACTS: &[ModelArtifact] = &[ModelArtifact {
    filename: "model.int8.onnx",
    url: "https://huggingface.co/csukuangfj/sherpa-onnx-pyannote-segmentation-3-0/resolve/main/model.int8.onnx",
    size_bytes: 1_540_506,
    sha256: "d582f4b4c6b48205de7e0643c57df0df5615a3c176189be3fc461e9d18827b5d",
}];

pub fn verified_manifest() -> &'static [ModelSpec] {
    &[
        ModelSpec {
            id: ModelId::SileroVadV6,
            display_name: "Silero VAD v6.3",
            upstream_repo: "snakers4/silero-vad@v6.3",
            tier: ResidencyTier::SessionHot,
            artifacts: SILERO_ARTIFACTS,
        },
        ModelSpec {
            id: ModelId::SmartTurnV3_2,
            display_name: "Pipecat Smart-Turn v3.2 (CPU INT8)",
            upstream_repo: "pipecat-ai/smart-turn-v3",
            tier: ResidencyTier::SessionHot,
            artifacts: SMART_TURN_ARTIFACTS,
        },
        ModelSpec {
            id: ModelId::ParakeetTdtV3Int8,
            display_name: "NVIDIA Parakeet TDT 0.6B v3 (INT8, 25 Languages)",
            upstream_repo: "csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8",
            tier: ResidencyTier::SessionHot,
            artifacts: PARAKEET_ARTIFACTS,
        },
        ModelSpec {
            id: ModelId::WhisperLargeV3TurboInt8,
            display_name: "Whisper Large v3 Turbo (INT8, 99+ Languages)",
            upstream_repo: "csukuangfj/sherpa-onnx-whisper-turbo",
            tier: ResidencyTier::OnDemandTtl,
            artifacts: WHISPER_TURBO_ARTIFACTS,
        },
        ModelSpec {
            id: ModelId::CampPlusSpeakerId,
            display_name: "3D-Speaker CAM++ (Voiceprint Embeddings)",
            upstream_repo: "k2-fsa/sherpa-onnx@speaker-recongition-models",
            tier: ResidencyTier::MeetingOnlyTtl,
            artifacts: CAMPPLUS_ARTIFACTS,
        },
        ModelSpec {
            id: ModelId::PyannoteSegmentation3Int8,
            display_name: "Pyannote Segmentation 3.0 (INT8 Diarization)",
            upstream_repo: "csukuangfj/sherpa-onnx-pyannote-segmentation-3-0",
            tier: ResidencyTier::MeetingOnlyTtl,
            artifacts: PYANNOTE_SEG_ARTIFACTS,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_entries_have_valid_sha256_and_exclude_moonshine() {
        let specs = verified_manifest();
        assert_eq!(specs.len(), 6);
        for spec in specs {
            assert!(!spec.display_name.to_lowercase().contains("moonshine"));
            for art in spec.artifacts {
                assert_eq!(
                    art.sha256.len(),
                    64,
                    "invalid hex length for {}",
                    art.filename
                );
                assert!(art.sha256.chars().all(|c| c.is_ascii_hexdigit()));
                assert!(art.size_bytes > 0);
            }
        }
    }
}
