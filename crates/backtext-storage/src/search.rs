use crate::{parse_dt, StorageEngine};
use anyhow::Result;
use backtext_core::*;
use chrono::{DateTime, Duration, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashMap;

pub(crate) fn encode_f32_vec(vec: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(vec.len() * 4);
    for val in vec {
        bytes.extend_from_slice(&val.to_le_bytes());
    }
    bytes
}

pub(crate) fn decode_f32_vec(bytes: &[u8]) -> Vec<f32> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|chunk| f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
        .collect()
}

pub(crate) fn sanitize_fts_query(raw: &str) -> String {
    let tokens: Vec<String> = raw
        .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
        .filter(|t| t.len() >= 2 && t.chars().any(|c| c.is_alphanumeric()))
        .take(12)
        .map(|t| format!("\"{}\"*", t.replace('"', "\"\"")))
        .collect();
    tokens.join(" OR ")
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn index_memory_document_precomputed_in_conn(
    conn: &Connection,
    doc_id: &str,
    source_kind: &str,
    title: &str,
    body: &str,
    snippet: &str,
    timestamp: DateTime<Utc>,
    project_tag: Option<&str>,
    meta_str: &str,
    emb_blob: &[u8],
) -> Result<()> {
    let ts_str = timestamp.to_rfc3339();
    let proj = project_tag.unwrap_or("");

    // O(log N) lookup by primary key `doc_id` instead of scanning UNINDEXED FTS5 `doc_id`!
    let existing: Option<Option<i64>> = conn
        .prepare_cached("SELECT fts_rowid FROM memory_vectors WHERE doc_id = ?1")?
        .query_row(params![doc_id], |r| r.get::<_, Option<i64>>(0))
        .optional()?;

    match existing {
        Some(Some(old_rowid)) => {
            conn.prepare_cached("DELETE FROM memory_fts WHERE rowid = ?1")?
                .execute(params![old_rowid])?;
        }
        Some(None) => {
            // Legacy row created before fts_rowid tracking
            conn.prepare_cached("DELETE FROM memory_fts WHERE doc_id = ?1")?
                .execute(params![doc_id])?;
        }
        None => {
            // Brand new document — zero FTS5 delete needed!
        }
    }

    conn.prepare_cached(
        "INSERT INTO memory_fts (doc_id, source_kind, title, body, project_tag)
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )?
    .execute(params![doc_id, source_kind, title, body, proj])?;
    let new_fts_rowid = conn.last_insert_rowid();

    conn.prepare_cached(
        "INSERT INTO memory_vectors (doc_id, source_kind, title, snippet, timestamp, project_tag, metadata_json, embedding_blob, fts_rowid)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
         ON CONFLICT(doc_id) DO UPDATE SET
            source_kind = excluded.source_kind,
            title = excluded.title,
            snippet = excluded.snippet,
            timestamp = excluded.timestamp,
            project_tag = excluded.project_tag,
            metadata_json = excluded.metadata_json,
            embedding_blob = excluded.embedding_blob,
            fts_rowid = excluded.fts_rowid",
    )?
    .execute(params![
        doc_id,
        source_kind,
        title,
        snippet,
        ts_str,
        project_tag,
        meta_str,
        emb_blob,
        new_fts_rowid
    ])?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn index_memory_document_in_conn(
    conn: &Connection,
    doc_id: &str,
    source_kind: &str,
    title: &str,
    body: &str,
    snippet: &str,
    timestamp: DateTime<Utc>,
    project_tag: Option<&str>,
    metadata: &serde_json::Value,
) -> Result<()> {
    let combined = format!("{title}\n{body}");
    let embedding = embed_text_local_256(&combined);
    let emb_blob = encode_f32_vec(&embedding);
    let meta_str = serde_json::to_string(metadata)?;
    index_memory_document_precomputed_in_conn(
        conn,
        doc_id,
        source_kind,
        title,
        body,
        snippet,
        timestamp,
        project_tag,
        &meta_str,
        &emb_blob,
    )
}

pub(crate) struct PrecomputedTranscriptDoc {
    pub(crate) doc_id: String,
    pub(crate) title: String,
    pub(crate) snippet: String,
    pub(crate) meta_str: String,
    pub(crate) emb_blob: Vec<u8>,
}

pub(crate) fn prepare_transcript_index_batch(
    segments: &[TranscriptSegment],
) -> Result<Vec<Option<PrecomputedTranscriptDoc>>> {
    let mut out = Vec::with_capacity(segments.len());
    for seg in segments {
        if seg.text.trim().is_empty() {
            out.push(None);
            continue;
        }
        let title = format!("{} (Meeting-Zitat)", seg.speaker_name);
        let snippet = format!("{}: {}", seg.speaker_name, seg.text);
        let combined = format!("{title}\n{}", seg.text);
        let embedding = embed_text_local_256(&combined);
        let emb_blob = encode_f32_vec(&embedding);
        let meta_str = serde_json::to_string(&serde_json::json!({
            "meeting_id": seg.meeting_id,
            "speaker": seg.speaker_name,
            "start_ms": seg.start_ms,
        }))?;
        out.push(Some(PrecomputedTranscriptDoc {
            doc_id: format!("transcript:{}", seg.id),
            title,
            snippet,
            meta_str,
            emb_blob,
        }));
    }
    Ok(out)
}

pub(crate) fn write_precomputed_segments_in_tx(
    tx: &Connection,
    segments: &[TranscriptSegment],
    precomputed: &[Option<PrecomputedTranscriptDoc>],
    now: DateTime<Utc>,
) -> Result<()> {
    {
        let mut stmt = tx.prepare_cached(
            "INSERT OR REPLACE INTO transcript_segments (
                id, meeting_id, speaker_label, speaker_name, person_id,
                channel, start_ms, end_ms, text, confidence
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        )?;
        for seg in segments {
            stmt.execute(params![
                seg.id,
                seg.meeting_id,
                seg.speaker_label,
                seg.speaker_name,
                seg.person_id,
                seg.channel.as_str(),
                seg.start_ms as i64,
                seg.end_ms as i64,
                seg.text,
                seg.confidence,
            ])?;
        }
    }

    for (seg, doc_opt) in segments.iter().zip(precomputed.iter()) {
        if let Some(doc) = doc_opt {
            index_memory_document_precomputed_in_conn(
                tx,
                &doc.doc_id,
                "transcript",
                &doc.title,
                &seg.text,
                &doc.snippet,
                now,
                None,
                &doc.meta_str,
                &doc.emb_blob,
            )?;
        }
    }
    Ok(())
}

/// Deletes a batch of `doc_id`s from `memory_fts` and `memory_vectors` in O(K log N)
/// using the cached `fts_rowid` instead of K full-table FTS5 scans.
pub(crate) fn delete_memory_docs_in_conn(conn: &Connection, doc_ids: &[String]) -> Result<()> {
    if doc_ids.is_empty() {
        return Ok(());
    }
    let mut legacy_missing: Vec<&str> = Vec::new();
    {
        let mut sel_rid =
            conn.prepare_cached("SELECT fts_rowid FROM memory_vectors WHERE doc_id = ?1")?;
        let mut del_fts_rid = conn.prepare_cached("DELETE FROM memory_fts WHERE rowid = ?1")?;
        let mut del_vec = conn.prepare_cached("DELETE FROM memory_vectors WHERE doc_id = ?1")?;

        for doc_id in doc_ids {
            let rid_opt: Option<Option<i64>> = sel_rid
                .query_row(params![doc_id], |r| r.get::<_, Option<i64>>(0))
                .optional()?;
            match rid_opt {
                Some(Some(rid)) => {
                    let _ = del_fts_rid.execute(params![rid]);
                    let _ = del_vec.execute(params![doc_id]);
                }
                Some(None) => {
                    legacy_missing.push(doc_id.as_str());
                    let _ = del_vec.execute(params![doc_id]);
                }
                None => {}
            }
        }
    }

    // Fallback for any rare legacy rows without fts_rowid: single chunked IN(...) delete
    for chunk in legacy_missing.chunks(400) {
        let placeholders = vec!["?"; chunk.len()].join(",");
        let sql = format!("DELETE FROM memory_fts WHERE doc_id IN ({placeholders})");
        let params_refs: Vec<&dyn rusqlite::ToSql> =
            chunk.iter().map(|s| s as &dyn rusqlite::ToSql).collect();
        let _ = conn.execute(&sql, params_refs.as_slice());
    }
    Ok(())
}

impl StorageEngine {
    // -------------------------------------------------------------------------
    // Indexing Helper (Hybrid FTS5 + 256-dim Vector Index)
    // -------------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    pub fn index_memory_document(
        &self,
        doc_id: &str,
        source_kind: &str,
        title: &str,
        body: &str,
        snippet: &str,
        timestamp: DateTime<Utc>,
        project_tag: Option<&str>,
        metadata: &serde_json::Value,
    ) -> Result<()> {
        let combined = format!("{title}\n{body}");
        let embedding = embed_text_local_256(&combined);
        let emb_blob = encode_f32_vec(&embedding);
        let meta_str = serde_json::to_string(metadata)?;
        let conn = self.conn.lock();
        index_memory_document_precomputed_in_conn(
            &conn,
            doc_id,
            source_kind,
            title,
            body,
            snippet,
            timestamp,
            project_tag,
            &meta_str,
            &emb_blob,
        )
    }

    pub fn get_memory_body(&self, doc_id: &str) -> Result<Option<String>> {
        let conn = self.conn.lock();
        let fts_rowid: Option<Option<i64>> = conn
            .prepare_cached("SELECT fts_rowid FROM memory_vectors WHERE doc_id = ?1")?
            .query_row(params![doc_id], |r| r.get::<_, Option<i64>>(0))
            .optional()?;

        if let Some(Some(rid)) = fts_rowid {
            let body: Option<String> = conn
                .prepare_cached("SELECT body FROM memory_fts WHERE rowid = ?1")?
                .query_row(params![rid], |r| r.get(0))
                .optional()?;
            if body.is_some() {
                return Ok(body);
            }
        }

        let body: Option<String> = conn
            .prepare_cached("SELECT body FROM memory_fts WHERE doc_id = ?1 LIMIT 1")?
            .query_row(params![doc_id], |r| r.get(0))
            .optional()?;
        Ok(body)
    }

    pub fn get_memory_document(&self, doc_id: &str) -> Result<Option<MemoryDocumentDetail>> {
        let conn = self.conn.lock();
        let row_opt = conn
            .prepare_cached(
                "SELECT doc_id, source_kind, title, snippet, timestamp, project_tag, metadata_json, fts_rowid
                 FROM memory_vectors WHERE doc_id = ?1",
            )?
            .query_row(params![doc_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, Option<i64>>(7)?,
                ))
            })
            .optional()?;

        let Some((id, source_kind, title, snippet, ts_str, project_tag, meta_json, fts_rowid)) =
            row_opt
        else {
            return Ok(None);
        };

        let mut body_opt: Option<String> = None;
        if let Some(rid) = fts_rowid {
            body_opt = conn
                .prepare_cached("SELECT body FROM memory_fts WHERE rowid = ?1")?
                .query_row(params![rid], |r| r.get(0))
                .optional()?;
        }
        if body_opt.is_none() {
            body_opt = conn
                .prepare_cached("SELECT body FROM memory_fts WHERE doc_id = ?1 LIMIT 1")?
                .query_row(params![&id], |r| r.get(0))
                .optional()?;
        }

        let body = body_opt
            .filter(|b| !b.trim().is_empty())
            .unwrap_or_else(|| snippet.clone());

        Ok(Some(MemoryDocumentDetail {
            doc_id: id,
            source_kind,
            title,
            snippet,
            body,
            timestamp: parse_dt(&ts_str),
            project_tag,
            metadata: serde_json::from_str(&meta_json).unwrap_or(serde_json::Value::Null),
        }))
    }

    pub fn search_hybrid(
        &self,
        query: &str,
        limit: usize,
        source_filter: Option<&str>,
        project_filter: Option<&str>,
        max_age_days: Option<u32>,
    ) -> Result<Vec<MemorySearchHit>> {
        use rusqlite::types::Value as SqlValue;

        let limit = limit.clamp(1, 50);
        let cutoff_iso =
            max_age_days.map(|days| (Utc::now() - Duration::days(days as i64)).to_rfc3339());
        let query_vec = embed_text_local_256(query);
        let fts_query = sanitize_fts_query(query);

        let sf_clean = source_filter
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "all");
        let pf_clean = project_filter.map(str::trim).filter(|s| !s.is_empty());

        let mut filter_clauses: Vec<String> = Vec::new();
        let mut filter_vals: Vec<SqlValue> = Vec::new();
        if let Some(sf) = sf_clean {
            filter_vals.push(SqlValue::Text(sf.to_string()));
            filter_clauses.push(format!("v.source_kind = ?{}", filter_vals.len()));
        }
        if let Some(pf) = pf_clean {
            filter_vals.push(SqlValue::Text(pf.to_lowercase()));
            filter_clauses.push(format!(
                "LOWER(COALESCE(v.project_tag, '')) = ?{}",
                filter_vals.len()
            ));
        }
        if let Some(ref cutoff) = cutoff_iso {
            filter_vals.push(SqlValue::Text(cutoff.clone()));
            filter_clauses.push(format!("v.timestamp >= ?{}", filter_vals.len()));
        }
        let extra_where = if filter_clauses.is_empty() {
            String::new()
        } else {
            format!(" AND {}", filter_clauses.join(" AND "))
        };

        struct Candidate {
            hit: MemorySearchHit,
            vec_sim: f32,
        }

        let conn = self.conn.lock();
        let mut rrf_scores: HashMap<String, f32> = HashMap::new();
        let mut seen_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut candidates: Vec<Candidate> = Vec::new();

        // 1. FTS5 BM25 Rank joined directly against memory_vectors with SQL filters
        if !fts_query.is_empty() {
            let fts_param_idx = filter_vals.len() + 1;
            let fts_sql = format!(
                "SELECT v.doc_id, v.source_kind, v.title, v.snippet, v.timestamp, v.project_tag, v.metadata_json, v.embedding_blob
                 FROM memory_fts
                 JOIN memory_vectors v ON v.doc_id = memory_fts.doc_id
                 WHERE memory_fts MATCH ?{fts_param_idx}{extra_where}
                 ORDER BY bm25(memory_fts) ASC
                 LIMIT 60"
            );
            let mut all_params = filter_vals.clone();
            all_params.push(SqlValue::Text(fts_query));
            let param_refs: Vec<&dyn rusqlite::ToSql> = all_params
                .iter()
                .map(|v| v as &dyn rusqlite::ToSql)
                .collect();

            let mut stmt = conn.prepare(&fts_sql)?;
            let fts_rows = stmt.query_map(param_refs.as_slice(), |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, Vec<u8>>(7)?,
                ))
            })?;

            for (rank_idx, row) in fts_rows.enumerate() {
                let (doc_id, source_kind, title, snippet, ts_str, project_tag, meta_str, blob) =
                    row?;
                let score = 1.0 / (40.0 + (rank_idx as f32));
                *rrf_scores.entry(doc_id.clone()).or_insert(0.0) += score * 1.35;
                if seen_ids.insert(doc_id.clone()) {
                    let doc_vec = decode_f32_vec(&blob);
                    let sim = cosine_similarity(&query_vec, &doc_vec).max(0.0);
                    let metadata: serde_json::Value =
                        serde_json::from_str(&meta_str).unwrap_or(serde_json::json!({}));
                    candidates.push(Candidate {
                        hit: MemorySearchHit {
                            id: doc_id,
                            source_kind,
                            title,
                            snippet,
                            timestamp: parse_dt(&ts_str),
                            score: 0.0,
                            project_tag,
                            metadata,
                        },
                        vec_sim: sim,
                    });
                }
            }
        }

        // 2. Semantic Vector Cosine Similarity + Recency Pool (filtered in SQL)
        let recency_where = if filter_clauses.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", filter_clauses.join(" AND "))
        };
        let vec_sql = format!(
            "SELECT v.doc_id, v.source_kind, v.title, v.snippet, v.timestamp, v.project_tag, v.metadata_json, v.embedding_blob
             FROM memory_vectors v
             {recency_where}
             ORDER BY v.timestamp DESC
             LIMIT 500"
        );
        let param_refs: Vec<&dyn rusqlite::ToSql> = filter_vals
            .iter()
            .map(|v| v as &dyn rusqlite::ToSql)
            .collect();
        let mut stmt = conn.prepare(&vec_sql)?;
        let rows = stmt.query_map(param_refs.as_slice(), |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, Vec<u8>>(7)?,
            ))
        })?;

        for row in rows {
            let (doc_id, source_kind, title, snippet, ts_str, project_tag, meta_str, blob) = row?;
            if !seen_ids.insert(doc_id.clone()) {
                continue;
            }
            let doc_vec = decode_f32_vec(&blob);
            let sim = cosine_similarity(&query_vec, &doc_vec).max(0.0);
            let metadata: serde_json::Value =
                serde_json::from_str(&meta_str).unwrap_or(serde_json::json!({}));

            candidates.push(Candidate {
                hit: MemorySearchHit {
                    id: doc_id,
                    source_kind,
                    title,
                    snippet,
                    timestamp: parse_dt(&ts_str),
                    score: 0.0,
                    project_tag,
                    metadata,
                },
                vec_sim: sim,
            });
        }

        // Rank by vector similarity to assign RRF score
        candidates.sort_by(|a, b| {
            b.vec_sim
                .partial_cmp(&a.vec_sim)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        for (rank_idx, cand) in candidates.iter().enumerate() {
            if cand.vec_sim > 0.05 || query.trim().is_empty() {
                let rrf = 1.0 / (45.0 + (rank_idx as f32));
                *rrf_scores.entry(cand.hit.id.clone()).or_insert(0.0) +=
                    rrf + (cand.vec_sim * 0.25);
            }
        }

        let mut results: Vec<MemorySearchHit> = candidates
            .into_iter()
            .filter_map(|mut c| {
                let combined = rrf_scores.get(&c.hit.id).copied().unwrap_or(0.0);
                if combined > 0.0 || query.trim().is_empty() {
                    c.hit.score = (combined * 12.0).clamp(0.05, 0.99);
                    Some(c.hit)
                } else {
                    None
                }
            })
            .collect();

        results.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        results.truncate(limit);
        Ok(results)
    }

    /// Literal search behind the search field: every word must occur (as a word start), best
    /// matches first, with the matching passage as excerpt. Unlike `search_hybrid` it never
    /// returns loosely related entries.
    pub fn search_text(
        &self,
        query: &str,
        source_kinds: &[&str],
        limit: usize,
    ) -> Result<Vec<TextSearchHit>> {
        let fts_query = query
            .split(|c: char| !c.is_alphanumeric())
            .filter(|t| !t.is_empty())
            .take(12)
            .map(|t| format!("\"{t}\"*"))
            .collect::<Vec<_>>()
            .join(" AND ");
        if fts_query.is_empty() {
            return Ok(Vec::new());
        }
        let mut args: Vec<rusqlite::types::Value> =
            vec![format!("{{title body}} : ({fts_query})").into()];
        let mut kind_filter = String::new();
        if !source_kinds.is_empty() {
            args.extend(source_kinds.iter().map(|k| k.to_string().into()));
            let marks = vec!["?"; source_kinds.len()].join(",");
            kind_filter = format!("AND v.source_kind IN ({marks})");
        }
        args.push((limit.clamp(1, 500) as i64).into());
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(&format!(
            "SELECT v.doc_id, v.source_kind, v.title,
                    snippet(memory_fts, 3, char(2), char(3), '…', 22), v.timestamp, v.metadata_json
             FROM memory_fts
             JOIN memory_vectors v ON v.doc_id = memory_fts.doc_id
             WHERE memory_fts MATCH ? {kind_filter}
             ORDER BY bm25(memory_fts, 0.0, 0.0, 6.0, 1.0, 0.0), v.timestamp DESC
             LIMIT ?"
        ))?;
        let hits = stmt
            .query_map(rusqlite::params_from_iter(args), |r| {
                Ok(TextSearchHit {
                    doc_id: r.get(0)?,
                    source_kind: r.get(1)?,
                    title: r.get(2)?,
                    excerpt: r.get(3)?,
                    timestamp: parse_dt(&r.get::<_, String>(4)?),
                    metadata: serde_json::from_str(&r.get::<_, String>(5)?).unwrap_or_default(),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(hits)
    }

    pub fn update_memory_vector_embedding(&self, doc_id: &str, embedding: &[f32]) -> Result<()> {
        if embedding.len() != EMBEDDING_DIM {
            return Ok(());
        }
        let blob = encode_f32_vec(embedding);
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE memory_vectors SET embedding_blob = ?2 WHERE doc_id = ?1",
            params![doc_id, blob],
        )?;
        Ok(())
    }
}
