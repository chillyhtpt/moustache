//! Embedded SQLite storage (WAL + FTS5), deterministic `app_rules` lookup,
//! pre-biasing hotword ranker, phonetic matching, snippets, and auto-learn store.

pub mod app_rules;
pub mod db;
pub mod dictionary;
pub mod filler;
pub mod learn;
pub mod meetings;
pub mod phonetic;
pub mod snippets;
pub mod style;
pub mod transcript;

pub use app_rules::{AppRule, MatchKind, resolve_rule};
pub use db::{
    ContextDatabase, ContextError, HistoryInsert, HistoryItem, HistoryStats, LearnedCandidate,
    SnippetEntry, count_words,
};
pub use dictionary::{BiasTerm, DictionaryEntry, rank_hotwords};
pub use filler::clean_fillers;
pub use learn::{extract_respellings, is_learnable};
pub use meetings::{
    ImportedMeeting, MeetingDetail, MeetingMode, MeetingSegment, MeetingSpeaker, MeetingStatus,
    MeetingSummary, SpeakerProfile, SpeakerSample, blob_to_embedding, embedding_to_blob,
    format_transcript,
};
pub use phonetic::{
    PhoneticMatcher, apply_dictionary_and_phonetic_passes, dictionary_replacements,
    is_common_english_word,
};
pub use snippets::{SnippetVars, expand_snippet};
pub use style::{StyleCategory, StyleProfile, classify_window};
pub use transcript::{
    MeetingCorrection, SegmentPiece, TranscriptBlock, apply_replacement, find_phrase,
    transcript_blocks,
};
