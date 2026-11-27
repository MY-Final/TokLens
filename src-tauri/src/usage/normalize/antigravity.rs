//! Antigravity generation steps: output includes thinking, cache read is separate.
//!
//! `cache_write` is always zero in the installed sample; a positive value has an
//! unverified relation to input, so it is flagged and excluded from the total.
//! The client stores no total, making every total `derived_from_buckets`.

use super::request_ledger::{self, RequestMeta, SessionMeta};
use crate::usage::{
    client::Client,
    model::{MessageRecord, SessionRecord, SourceKind},
    tokens::{
        RawTokenCounts, UNKNOWN_CACHE_WRITE_RELATION, UNKNOWN_TOTAL_INCOMPLETE, UsageTotalBasis,
    },
};

fn strip_confirmed_zero(relations: &mut Vec<&'static str>, cache_write: Option<u64>) {
    // Proto3 omits zero scalars. A known zero carries no unknown relation;
    // only a positive, unverified cache write should stay flagged.
    if cache_write == Some(0) {
        relations.retain(|relation| *relation != UNKNOWN_CACHE_WRITE_RELATION);
    }
}

pub fn request(session_id: &str, meta: RequestMeta, raw: &RawTokenCounts) -> MessageRecord {
    let mut message = request_ledger::request(Client::Antigravity, session_id, meta, raw);
    strip_confirmed_zero(&mut message.usage.unknown_relations, raw.cache_write);
    request_ledger::classify_request_source(&mut message);
    message
}

pub fn session(
    meta: SessionMeta,
    messages: &[MessageRecord],
    counts: &[RawTokenCounts],
    partial: bool,
) -> SessionRecord {
    let mut session = request_ledger::session(Client::Antigravity, meta, messages, counts, partial);
    strip_confirmed_zero(
        &mut session.usage.unknown_relations,
        super::sum_complete_counts(counts).cache_write,
    );
    session.usage.unknown_relations.extend(
        messages
            .iter()
            .flat_map(|message| message.usage.unknown_relations.iter().copied()),
    );
    // A skipped or malformed generation means the remaining sum is not the
    // session's complete usage; keep the known buckets but not a made-up total.
    if partial {
        session.usage.total_tokens = None;
        session.usage.total_basis = UsageTotalBasis::Unavailable;
        session
            .usage
            .unknown_relations
            .push(UNKNOWN_TOTAL_INCOMPLETE);
    }
    session.usage.unknown_relations.sort_unstable();
    session.usage.unknown_relations.dedup();
    if session.usage.total_tokens.is_some() {
        session.source_kind = SourceKind::Derived;
    }
    session
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::tokens::UNKNOWN_CACHE_WRITE_RELATION;

    fn meta(key: &str) -> RequestMeta {
        RequestMeta {
            key: key.into(),
            model: Some("gemini-4-hydrogen".into()),
            agent: None,
            created_ms: Some(1_791_849_600_000),
            completed_ms: None,
            sidechain: false,
            source_ref: key.into(),
        }
    }
    fn counts(cache_write: u64) -> RawTokenCounts {
        RawTokenCounts {
            input: Some(15_343),
            output: Some(294),
            reasoning: Some(201),
            cache_read: Some(35_157),
            cache_write: Some(cache_write),
            client_total: None,
        }
    }
    fn session_meta() -> SessionMeta {
        SessionMeta {
            id: "s".into(),
            parent: None,
            project: None,
            start_ms: None,
            end_ms: None,
        }
    }

    #[test]
    fn thinking_is_part_of_output_and_cache_read_is_independent() {
        let raw = counts(0);
        let record = request("s", meta("gen:2"), &raw);
        assert_eq!(record.usage.buckets.input, Some(15_343));
        assert_eq!(record.usage.buckets.output, Some(93));
        assert_eq!(record.usage.buckets.reasoning, Some(201));
        assert_eq!(record.usage.buckets.cache_read, Some(35_157));
        assert_eq!(record.usage.buckets.cache_write, Some(0));
        // input + output + cache_read; zero cache write is known and unflagged.
        assert_eq!(record.usage.total_tokens, Some(50_794));
        assert_eq!(
            record.usage.total_basis,
            UsageTotalBasis::DerivedFromBuckets
        );
        assert_eq!(record.source_kind, SourceKind::Derived);
        assert!(record.usage.unknown_relations.is_empty());
    }

    #[test]
    fn positive_cache_write_stays_flagged_and_outside_total() {
        let raw = counts(7);
        let record = request("s", meta("gen:2"), &raw);
        assert_eq!(record.usage.total_tokens, Some(50_794));
        assert!(
            record
                .usage
                .unknown_relations
                .contains(&UNKNOWN_CACHE_WRITE_RELATION)
        );
    }

    #[test]
    fn partial_session_keeps_buckets_but_not_a_total() {
        let raw = counts(0);
        let message = request("s", meta("gen:2"), &raw);
        let complete = session(
            session_meta(),
            std::slice::from_ref(&message),
            &[raw],
            false,
        );
        assert_eq!(complete.usage.total_tokens, Some(50_794));
        assert_eq!(complete.source_kind, SourceKind::Derived);
        let partial = session(session_meta(), &[message], &[raw], true);
        assert_eq!(partial.usage.buckets.cache_read, Some(35_157));
        assert_eq!(partial.usage.total_tokens, None);
        assert_eq!(partial.usage.total_basis, UsageTotalBasis::Unavailable);
        assert!(
            partial
                .usage
                .unknown_relations
                .contains(&UNKNOWN_TOTAL_INCOMPLETE)
        );
    }
}
