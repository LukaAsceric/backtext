use crate::search::{decode_f32_vec, encode_f32_vec};
use crate::{parse_dt, StorageEngine};
use anyhow::Result;
use backtext_core::*;
use chrono::Utc;
use rusqlite::{params, OptionalExtension};
use std::collections::HashMap;

type PersonVoiceprintRow = (Option<Vec<u8>>, String, i64, f64);

impl StorageEngine {
    // -------------------------------------------------------------------------
    // People & Speaker Voiceprints
    // -------------------------------------------------------------------------

    pub fn list_persons(&self) -> Result<Vec<Person>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT p.id, p.full_name, p.email, p.company, p.role_notes,
                    p.voiceprint_samples, p.voiceprint_confidence, p.voiceprint_model,
                    p.open_commitments_json, p.last_seen_at,
                    COALESCE(mp.mtg_cnt, 0) as mtg_cnt
             FROM persons p
             LEFT JOIN (
                 SELECT person_id, COUNT(DISTINCT meeting_id) AS mtg_cnt
                 FROM meeting_participants
                 WHERE person_id IS NOT NULL
                 GROUP BY person_id
             ) mp ON mp.person_id = p.id
             ORDER BY COALESCE(p.last_seen_at, '') DESC, p.full_name ASC",
        )?;
        let items = stmt
            .query_map([], |row| {
                let model_raw: String = row
                    .get::<_, Option<String>>(7)?
                    .unwrap_or_else(default_voiceprint_model);
                let commits_json: String = row.get(8)?;
                let last_str: Option<String> = row.get(9)?;
                let db_cnt: u32 = row.get(10)?;
                Ok(Person {
                    id: row.get(0)?,
                    full_name: row.get(1)?,
                    email: row.get(2)?,
                    company: row.get(3)?,
                    role_notes: row.get(4)?,
                    voiceprint_samples: row.get(5)?,
                    voiceprint_confidence: row.get(6)?,
                    voiceprint_model: normalize_voiceprint_model(&model_raw).to_string(),
                    meeting_count: db_cnt,
                    open_commitments: serde_json::from_str(&commits_json).unwrap_or_default(),
                    last_seen_at: last_str.map(|s| parse_dt(&s)),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(items)
    }

    pub fn get_person_by_id(&self, person_id: &str) -> Result<Option<Person>> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT p.id, p.full_name, p.email, p.company, p.role_notes,
                    p.voiceprint_samples, p.voiceprint_confidence, p.voiceprint_model,
                    p.open_commitments_json, p.last_seen_at,
                    (SELECT COUNT(DISTINCT mp.meeting_id) FROM meeting_participants mp WHERE mp.person_id = p.id) as mtg_cnt
             FROM persons p
             WHERE p.id = ?1",
            params![person_id],
            |row| {
                let model_raw: String = row
                    .get::<_, Option<String>>(7)?
                    .unwrap_or_else(default_voiceprint_model);
                let commits_json: String = row.get(8)?;
                let last_str: Option<String> = row.get(9)?;
                let db_cnt: u32 = row.get(10)?;
                Ok(Person {
                    id: row.get(0)?,
                    full_name: row.get(1)?,
                    email: row.get(2)?,
                    company: row.get(3)?,
                    role_notes: row.get(4)?,
                    voiceprint_samples: row.get(5)?,
                    voiceprint_confidence: row.get(6)?,
                    voiceprint_model: normalize_voiceprint_model(&model_raw).to_string(),
                    meeting_count: db_cnt,
                    open_commitments: serde_json::from_str(&commits_json).unwrap_or_default(),
                    last_seen_at: last_str.map(|s| parse_dt(&s)),
                })
            },
        )
        .optional()
        .map_err(Into::into)
    }

    fn find_person_by_name_or_email(
        &self,
        name: &str,
        email: Option<&str>,
    ) -> Result<Option<Person>> {
        let conn = self.conn.lock();
        let clean_name = name.trim();
        let clean_email = email.map(str::trim).filter(|e| !e.is_empty());
        conn.query_row(
            "SELECT p.id, p.full_name, p.email, p.company, p.role_notes,
                    p.voiceprint_samples, p.voiceprint_confidence, p.voiceprint_model,
                    p.open_commitments_json, p.last_seen_at,
                    (SELECT COUNT(DISTINCT mp.meeting_id) FROM meeting_participants mp WHERE mp.person_id = p.id) as mtg_cnt
             FROM persons p
             WHERE LOWER(p.full_name) = LOWER(?1)
                OR (?2 IS NOT NULL AND p.email IS NOT NULL AND LOWER(p.email) = LOWER(?2))
             LIMIT 1",
            params![clean_name, clean_email],
            |row| {
                let model_raw: String = row
                    .get::<_, Option<String>>(7)?
                    .unwrap_or_else(default_voiceprint_model);
                let commits_json: String = row.get(8)?;
                let last_str: Option<String> = row.get(9)?;
                let db_cnt: u32 = row.get(10)?;
                Ok(Person {
                    id: row.get(0)?,
                    full_name: row.get(1)?,
                    email: row.get(2)?,
                    company: row.get(3)?,
                    role_notes: row.get(4)?,
                    voiceprint_samples: row.get(5)?,
                    voiceprint_confidence: row.get(6)?,
                    voiceprint_model: normalize_voiceprint_model(&model_raw).to_string(),
                    meeting_count: db_cnt,
                    open_commitments: serde_json::from_str(&commits_json).unwrap_or_default(),
                    last_seen_at: last_str.map(|s| parse_dt(&s)),
                })
            },
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn upsert_person(&self, person: &Person) -> Result<()> {
        let commits_json = serde_json::to_string(&person.open_commitments)?;
        let last_seen = person.last_seen_at.map(|dt| dt.to_rfc3339());
        let model = normalize_voiceprint_model(&person.voiceprint_model);
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO persons (id, full_name, email, company, role_notes, voiceprint_model, voiceprint_samples, voiceprint_confidence, open_commitments_json, last_seen_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(id) DO UPDATE SET
                full_name = excluded.full_name,
                email = COALESCE(excluded.email, persons.email),
                company = COALESCE(excluded.company, persons.company),
                role_notes = excluded.role_notes,
                open_commitments_json = excluded.open_commitments_json,
                last_seen_at = COALESCE(excluded.last_seen_at, persons.last_seen_at)",
            params![
                person.id,
                person.full_name,
                person.email,
                person.company,
                person.role_notes,
                model,
                person.voiceprint_samples,
                person.voiceprint_confidence,
                commits_json,
                last_seen,
            ],
        )?;
        Ok(())
    }

    pub fn save_person_voiceprint(
        &self,
        person_id: &str,
        embedding: &[f32],
        samples: u32,
        confidence: f32,
    ) -> Result<()> {
        self.save_person_voiceprint_with_model(
            person_id,
            embedding,
            VOICEPRINT_MODEL_DSP,
            samples,
            confidence,
        )
    }

    pub fn save_person_voiceprint_with_model(
        &self,
        person_id: &str,
        embedding: &[f32],
        model: &str,
        samples: u32,
        confidence: f32,
    ) -> Result<()> {
        let mut normalized = embedding.to_vec();
        l2_normalize(&mut normalized);
        let blob = encode_f32_vec(&normalized);
        let model = normalize_voiceprint_model(model);
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE persons SET voiceprint_blob = ?2, voiceprint_model = ?3, voiceprint_samples = ?4, voiceprint_confidence = ?5 WHERE id = ?1",
            params![person_id, blob, model, samples, confidence],
        )?;
        Ok(())
    }

    pub fn list_person_voiceprints(&self) -> Result<Vec<(Person, Vec<f32>)>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, full_name, email, company, role_notes, voiceprint_samples, voiceprint_confidence, voiceprint_model, open_commitments_json, last_seen_at, voiceprint_blob
             FROM persons WHERE voiceprint_blob IS NOT NULL",
        )?;
        let rows = stmt
            .query_map([], |row| {
                let model_raw: String = row
                    .get::<_, Option<String>>(7)?
                    .unwrap_or_else(default_voiceprint_model);
                let commits_json: String = row.get(8)?;
                let last_str: Option<String> = row.get(9)?;
                let blob: Vec<u8> = row.get(10)?;
                let person = Person {
                    id: row.get(0)?,
                    full_name: row.get(1)?,
                    email: row.get(2)?,
                    company: row.get(3)?,
                    role_notes: row.get(4)?,
                    voiceprint_samples: row.get(5)?,
                    voiceprint_confidence: row.get(6)?,
                    voiceprint_model: normalize_voiceprint_model(&model_raw).to_string(),
                    meeting_count: 1,
                    open_commitments: serde_json::from_str(&commits_json).unwrap_or_default(),
                    last_seen_at: last_str.map(|s| parse_dt(&s)),
                };
                Ok((person, decode_f32_vec(&blob)))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn save_meeting_participant_voiceprint(
        &self,
        meeting_id: &str,
        speaker_label: &str,
        embedding: &[f32],
    ) -> Result<()> {
        self.save_meeting_participant_voiceprint_with_model(
            meeting_id,
            speaker_label,
            embedding,
            VOICEPRINT_MODEL_DSP,
        )
    }

    pub fn save_meeting_participant_voiceprint_with_model(
        &self,
        meeting_id: &str,
        speaker_label: &str,
        embedding: &[f32],
        model: &str,
    ) -> Result<()> {
        let norm_sq: f32 = embedding.iter().map(|x| x * x).sum();
        if embedding.is_empty() || norm_sq <= 0.05 {
            return Ok(());
        }
        let mut normalized = embedding.to_vec();
        l2_normalize(&mut normalized);
        let blob = encode_f32_vec(&normalized);
        let model = normalize_voiceprint_model(model);
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE meeting_participants SET voiceprint_blob = ?3, voiceprint_model = ?4
             WHERE meeting_id = ?1 AND speaker_label = ?2",
            params![meeting_id, speaker_label, blob, model],
        )?;
        Ok(())
    }

    pub fn get_meeting_participant_voiceprint(
        &self,
        meeting_id: &str,
        speaker_label: &str,
    ) -> Result<Option<Vec<f32>>> {
        Ok(self
            .get_meeting_participant_voiceprint_with_model(meeting_id, speaker_label)?
            .map(|(v, _)| v))
    }

    pub fn get_meeting_participant_voiceprint_with_model(
        &self,
        meeting_id: &str,
        speaker_label: &str,
    ) -> Result<Option<(Vec<f32>, String)>> {
        let conn = self.conn.lock();
        let row_opt: Option<(Option<Vec<u8>>, Option<String>)> = conn
            .query_row(
                "SELECT voiceprint_blob, voiceprint_model FROM meeting_participants
                 WHERE meeting_id = ?1 AND speaker_label = ?2",
                params![meeting_id, speaker_label],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if let Some((Some(blob), model_opt)) = row_opt {
            let vec = decode_f32_vec(&blob);
            let norm_sq: f32 = vec.iter().map(|x| x * x).sum();
            if norm_sq > 0.05 {
                let model = normalize_voiceprint_model(
                    model_opt.as_deref().unwrap_or(VOICEPRINT_MODEL_DSP),
                )
                .to_string();
                return Ok(Some((vec, model)));
            }
        }
        Ok(None)
    }

    /// Retroactively promotes an unidentified cluster (e.g. `SPK_1`) across all segments
    /// and participant metadata once its stabilized acoustic centroid matches a known voiceprint.
    #[allow(clippy::too_many_arguments)]
    pub fn rename_meeting_speaker_cluster(
        &self,
        meeting_id: &str,
        old_label: &str,
        new_label: &str,
        display_name: &str,
        person_id: Option<&str>,
        email: Option<&str>,
        is_self: bool,
        source: IdentificationSource,
        confidence: f32,
    ) -> Result<()> {
        let conn = self.conn.lock();
        if old_label != new_label {
            // Merge into existing target participant row if present, preserving talk time & best voiceprint
            let existing_target: Option<(i64, Option<Vec<u8>>, Option<String>)> = conn
                .query_row(
                    "SELECT talk_time_ms, voiceprint_blob, voiceprint_model FROM meeting_participants
                     WHERE meeting_id = ?1 AND speaker_label = ?2",
                    params![meeting_id, new_label],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let old_row: Option<(i64, Option<Vec<u8>>, Option<String>)> = conn
                .query_row(
                    "SELECT talk_time_ms, voiceprint_blob, voiceprint_model FROM meeting_participants
                     WHERE meeting_id = ?1 AND speaker_label = ?2",
                    params![meeting_id, old_label],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;

            if let Some((target_talk, target_vp, target_model)) = existing_target {
                let (old_talk, old_vp, old_model) = old_row.unwrap_or((0, None, None));
                let target_is_neural =
                    target_vp.is_some() && target_model.as_deref() == Some(VOICEPRINT_MODEL_NEURAL);
                let old_is_neural =
                    old_vp.is_some() && old_model.as_deref() == Some(VOICEPRINT_MODEL_NEURAL);
                let (merged_vp, merged_model) = if target_is_neural {
                    (target_vp, target_model)
                } else if old_is_neural {
                    (old_vp, old_model)
                } else if target_vp.is_some() {
                    (target_vp, target_model)
                } else {
                    (old_vp, old_model)
                };
                conn.execute(
                    "UPDATE meeting_participants
                     SET display_name = ?3,
                         person_id = COALESCE(?4, person_id),
                         email = COALESCE(?5, email),
                         is_self = ?6,
                         identification_source = ?7,
                         confidence = MAX(confidence, ?8),
                         talk_time_ms = ?9,
                         voiceprint_blob = COALESCE(?10, voiceprint_blob),
                         voiceprint_model = COALESCE(?11, voiceprint_model)
                     WHERE meeting_id = ?1 AND speaker_label = ?2",
                    params![
                        meeting_id,
                        new_label,
                        display_name,
                        person_id,
                        email,
                        is_self as i64,
                        source.as_str(),
                        confidence,
                        target_talk + old_talk,
                        merged_vp,
                        merged_model,
                    ],
                )?;
                conn.execute(
                    "DELETE FROM meeting_participants WHERE meeting_id = ?1 AND speaker_label = ?2",
                    params![meeting_id, old_label],
                )?;
            } else {
                conn.execute(
                    "UPDATE meeting_participants
                     SET speaker_label = ?3,
                         display_name = ?4,
                         person_id = COALESCE(?5, person_id),
                         email = COALESCE(?6, email),
                         is_self = ?7,
                         identification_source = ?8,
                         confidence = MAX(confidence, ?9)
                     WHERE meeting_id = ?1 AND speaker_label = ?2",
                    params![
                        meeting_id,
                        old_label,
                        new_label,
                        display_name,
                        person_id,
                        email,
                        is_self as i64,
                        source.as_str(),
                        confidence,
                    ],
                )?;
            }
        } else {
            conn.execute(
                "UPDATE meeting_participants
                 SET display_name = ?3,
                     person_id = COALESCE(?4, person_id),
                     email = COALESCE(?5, email),
                     is_self = ?6,
                     identification_source = ?7,
                     confidence = MAX(confidence, ?8)
                 WHERE meeting_id = ?1 AND speaker_label = ?2",
                params![
                    meeting_id,
                    old_label,
                    display_name,
                    person_id,
                    email,
                    is_self as i64,
                    source.as_str(),
                    confidence,
                ],
            )?;
        }

        conn.execute(
            "UPDATE transcript_segments
             SET speaker_label = ?3, speaker_name = ?4, person_id = COALESCE(?5, person_id)
             WHERE meeting_id = ?1 AND speaker_label = ?2",
            params![meeting_id, old_label, new_label, display_name, person_id],
        )?;
        Ok(())
    }

    /// Checks whether a legacy DSP probe embedding matches the user's calibrated `self_voiceprint`.
    pub fn match_self_voiceprint(
        &self,
        sample_embedding: &[f32],
        threshold: f32,
    ) -> Result<Option<(String, f32)>> {
        self.match_self_voiceprint_for_model(sample_embedding, VOICEPRINT_MODEL_DSP, threshold)
    }

    /// Checks whether a probe embedding matches the user's calibrated `self_voiceprint`
    /// strictly within the same embedding model space (`wespeaker_v2` vs `dsp_v1`).
    pub fn match_self_voiceprint_for_model(
        &self,
        sample_embedding: &[f32],
        model: &str,
        threshold: f32,
    ) -> Result<Option<(String, f32)>> {
        let probe_norm: f32 = sample_embedding.iter().map(|x| x * x).sum();
        if sample_embedding.is_empty() || probe_norm <= 0.05 {
            return Ok(None);
        }
        let target_model = normalize_voiceprint_model(model);
        let profile = self.get_user_profile()?;
        if normalize_voiceprint_model(&profile.self_voiceprint_model) != target_model {
            return Ok(None);
        }
        if let Some(ref self_vp) = profile.self_voiceprint {
            let vp_norm: f32 = self_vp.iter().map(|x| x * x).sum();
            if vp_norm > 0.05 && self_vp.len() == sample_embedding.len() {
                let sim = cosine_similarity(sample_embedding, self_vp);
                if sim >= threshold {
                    return Ok(Some((profile.display_name, sim)));
                }
            }
        }
        Ok(None)
    }

    pub fn match_voiceprint(
        &self,
        sample_embedding: &[f32],
        calendar_emails: &[String],
        threshold: f32,
    ) -> Result<Option<(Person, f32)>> {
        self.match_voiceprint_for_model(
            sample_embedding,
            VOICEPRINT_MODEL_DSP,
            calendar_emails,
            &[],
            threshold,
        )
    }

    /// Matches a legacy DSP acoustic embedding against enrolled Person voiceprints.
    pub fn match_voiceprint_excluding(
        &self,
        sample_embedding: &[f32],
        calendar_emails: &[String],
        excluded_person_ids: &[String],
        threshold: f32,
    ) -> Result<Option<(Person, f32)>> {
        self.match_voiceprint_for_model(
            sample_embedding,
            VOICEPRINT_MODEL_DSP,
            calendar_emails,
            excluded_person_ids,
            threshold,
        )
    }

    /// Matches an embedding strictly against enrolled Person voiceprints from the SAME model
    /// family (`wespeaker_v2` neural embeddings OR `dsp_v1` legacy DSP embeddings), enforcing
    /// gallery-size-calibrated thresholds, strict runner-up margin guards, and bounded calendar
    /// priors so hit precision stays high even with many saved speaker profiles.
    pub fn match_voiceprint_for_model(
        &self,
        sample_embedding: &[f32],
        model: &str,
        calendar_emails: &[String],
        excluded_person_ids: &[String],
        threshold: f32,
    ) -> Result<Option<(Person, f32)>> {
        let probe_norm: f32 = sample_embedding.iter().map(|x| x * x).sum();
        if sample_embedding.is_empty() || probe_norm <= 0.05 {
            return Ok(None);
        }
        let target_model = normalize_voiceprint_model(model);
        let is_neural = target_model == VOICEPRINT_MODEL_NEURAL;
        let cal_boost = if is_neural { 0.025_f32 } else { 0.03_f32 };
        let base_margin = if is_neural { 0.08_f32 } else { 0.05_f32 };
        let strict_min_margin = if is_neural { 0.045_f32 } else { 0.03_f32 };
        let very_high_conf = if is_neural { 0.86_f32 } else { 0.92_f32 };

        let candidates = self.list_person_voiceprints()?;
        let mut eligible_gallery_count: usize = 0;
        let mut best: Option<(Person, f32, f32)> = None; // (person, boosted_sim, raw_sim)
        let mut second_best_sim: f32 = -1.0;

        for (person, vp) in candidates {
            if normalize_voiceprint_model(&person.voiceprint_model) != target_model {
                continue;
            }
            if vp.len() != sample_embedding.len() {
                continue;
            }
            let vp_norm: f32 = vp.iter().map(|x| x * x).sum();
            if vp_norm <= 0.05 {
                continue;
            }
            eligible_gallery_count += 1;
            if excluded_person_ids.iter().any(|id| id == &person.id) {
                continue;
            }
            let raw_sim = cosine_similarity(sample_embedding, &vp);
            let mut sim = raw_sim;
            // Small calendar attendee prior boost only when raw acoustic similarity is already plausible
            if let Some(ref email) = person.email {
                if calendar_emails
                    .iter()
                    .any(|ce| ce.eq_ignore_ascii_case(email))
                {
                    sim = (sim + cal_boost).min(0.99);
                }
            }
            if best.as_ref().map(|(_, b, _)| sim > *b).unwrap_or(true) {
                if let Some((_, prev_best, _)) = best {
                    second_best_sim = second_best_sim.max(prev_best);
                }
                best = Some((person, sim, raw_sim));
            } else {
                second_best_sim = second_best_sim.max(sim);
            }
        }

        // With many enrolled profiles (large gallery), raise required similarity & margin smoothly
        // to control false-accept rates as candidate collisions increase.
        let gallery_bonus = if eligible_gallery_count >= 5 {
            let factor = ((eligible_gallery_count as f32) / 3.0).ln().max(0.0);
            (factor * 0.018).min(0.055)
        } else {
            0.0
        };
        let margin_bonus = if eligible_gallery_count >= 5 {
            let factor = ((eligible_gallery_count as f32) / 3.0).ln().max(0.0);
            (factor * 0.012).min(0.035)
        } else {
            0.0
        };
        let effective_threshold = (threshold + gallery_bonus).min(0.93);
        let effective_margin = base_margin + margin_bonus;
        let raw_floor = (effective_threshold - 0.02).max(0.0);

        if let Some((person, best_sim, raw_sim)) = best {
            if best_sim >= effective_threshold && raw_sim >= raw_floor {
                let gap = best_sim - second_best_sim;
                // Never bypass runner-up separation completely: even very high cosine scores must
                // still maintain a meaningful lead over the next-closest stored voiceprint.
                let clear_margin = second_best_sim < 0.0
                    || gap >= effective_margin
                    || (best_sim >= very_high_conf && gap >= strict_min_margin);
                if clear_margin {
                    return Ok(Some((person, best_sim)));
                }
            }
        }
        Ok(None)
    }

    /// Renames a speaker cluster across a meeting, links or creates the Person record,
    /// and updates the person's learned voiceprint centroid whenever real audio exists.
    pub fn assign_speaker_identity(
        &self,
        meeting_id: &str,
        speaker_label: &str,
        person_name: &str,
        person_email: Option<&str>,
        sample_embedding: Option<&[f32]>,
    ) -> Result<Person> {
        self.assign_speaker_identity_with_model(
            meeting_id,
            speaker_label,
            person_name,
            person_email,
            sample_embedding.map(|v| (v, VOICEPRINT_MODEL_DSP)),
        )
    }

    /// Merges a verified voiceprint embedding into a Person's stored centroid while strictly
    /// preserving model-space separation (`wespeaker_v2` vs legacy `dsp_v1`).
    fn merge_person_voiceprint_centroid(
        &self,
        person_id: &str,
        new_vec: &[f32],
        incoming_model: &str,
    ) -> Result<()> {
        let norm_sq: f32 = new_vec.iter().map(|x| x * x).sum();
        if new_vec.is_empty() || norm_sq <= 0.05 {
            return Ok(());
        }
        let incoming_norm = normalize_voiceprint_model(incoming_model);
        let current_vp = self
            .list_person_voiceprints()?
            .into_iter()
            .find(|(p, _)| p.id == person_id);

        match current_vp {
            Some((existing_p, old_vec)) => {
                let existing_norm = normalize_voiceprint_model(&existing_p.voiceprint_model);
                if existing_norm == incoming_norm {
                    let merged = update_voiceprint_centroid(
                        &old_vec,
                        existing_p.voiceprint_samples.max(1),
                        new_vec,
                    );
                    let new_count = existing_p.voiceprint_samples + 1;
                    let base_conf = if incoming_norm == VOICEPRINT_MODEL_NEURAL {
                        0.90
                    } else {
                        0.82
                    };
                    let conf = (base_conf + (new_count as f32 * 0.015)).min(0.99);
                    self.save_person_voiceprint_with_model(
                        person_id,
                        &merged,
                        incoming_norm,
                        new_count,
                        conf,
                    )?;
                } else if incoming_norm == VOICEPRINT_MODEL_NEURAL {
                    // Cleanly upgrade legacy DSP profile to superior neural WeSpeaker ResNet34!
                    self.save_person_voiceprint_with_model(
                        person_id,
                        new_vec,
                        VOICEPRINT_MODEL_NEURAL,
                        1,
                        0.91,
                    )?;
                }
                // else: person already has neural `wespeaker_v2`, ignore legacy `dsp_v1` fallback
            }
            None => {
                let init_conf = if incoming_norm == VOICEPRINT_MODEL_NEURAL {
                    0.91
                } else {
                    0.84
                };
                self.save_person_voiceprint_with_model(
                    person_id,
                    new_vec,
                    incoming_norm,
                    1,
                    init_conf,
                )?;
            }
        }
        Ok(())
    }

    /// Combines two meeting-level cluster voiceprints safely (averaging within the same model
    /// family, upgrading legacy DSP to neural, never downgrading neural to DSP).
    fn blend_cluster_voiceprints(
        target_vp: Option<(Vec<f32>, String)>,
        source_vp: Option<(Vec<f32>, String)>,
    ) -> Option<(Vec<f32>, String)> {
        match (target_vp, source_vp) {
            (Some((t_vec, t_model)), Some((s_vec, s_model))) => {
                let tm = normalize_voiceprint_model(&t_model);
                let sm = normalize_voiceprint_model(&s_model);
                if tm == sm && t_vec.len() == s_vec.len() {
                    let mut blended: Vec<f32> = t_vec
                        .iter()
                        .zip(s_vec.iter())
                        .map(|(a, b)| (a + b) * 0.5)
                        .collect();
                    l2_normalize(&mut blended);
                    Some((blended, tm.to_string()))
                } else if sm == VOICEPRINT_MODEL_NEURAL {
                    Some((s_vec, VOICEPRINT_MODEL_NEURAL.to_string()))
                } else {
                    Some((t_vec, tm.to_string()))
                }
            }
            (Some(t), None) => Some(t),
            (None, Some(s)) => Some(s),
            (None, None) => None,
        }
    }

    /// Model-aware speaker identity assignment:
    /// - Same model (`wespeaker_v2` + `wespeaker_v2` or `dsp_v1` + `dsp_v1`): merges centroid cleanly.
    /// - Legacy `dsp_v1` upgraded by neural `wespeaker_v2`: cleanly replaces DSP vector with neural vector.
    /// - Existing neural `wespeaker_v2` never downgraded by a fallback `dsp_v1` vector.
    /// - If another speaker cluster in the same meeting already belongs to this person,
    ///   automatically merges both clusters (segments, talk time, and voiceprint) into one participant!
    pub fn assign_speaker_identity_with_model(
        &self,
        meeting_id: &str,
        speaker_label: &str,
        person_name: &str,
        person_email: Option<&str>,
        sample_embedding: Option<(&[f32], &str)>,
    ) -> Result<Person> {
        let explicit_valid = sample_embedding
            .filter(|(s, _)| s.iter().map(|x| x * x).sum::<f32>() > 0.05)
            .map(|(s, m)| (s.to_vec(), normalize_voiceprint_model(m).to_string()));
        let resolved_embedding = match explicit_valid {
            Some(pair) => Some(pair),
            None => {
                self.get_meeting_participant_voiceprint_with_model(meeting_id, speaker_label)?
            }
        };

        let existing = self.find_person_by_name_or_email(person_name, person_email)?;

        let person = if let Some(mut p) = existing {
            p.last_seen_at = Some(Utc::now());
            if person_email.is_some() && p.email.is_none() {
                p.email = person_email.map(|e| e.to_string());
            }
            self.upsert_person(&p)?;
            p
        } else {
            let p = Person {
                id: format!("per_{}", uuid::Uuid::new_v4().simple()),
                full_name: person_name.trim().to_string(),
                email: person_email.map(|s| s.to_string()),
                company: None,
                role_notes: "Aus Meeting-Sprecher-Zuordnung gelernt.".into(),
                voiceprint_samples: 0,
                voiceprint_confidence: 0.0,
                voiceprint_model: resolved_embedding
                    .as_ref()
                    .map(|(_, m)| m.clone())
                    .unwrap_or_else(default_voiceprint_model),
                meeting_count: 1,
                open_commitments: vec![],
                last_seen_at: Some(Utc::now()),
            };
            self.upsert_person(&p)?;
            p
        };

        // Capture the person's pre-assignment voiceprint so an accidental auto-merge can be undone losslessly.
        let person_vp_before = self.capture_person_voiceprint_snapshot(&person.id)?;

        // Only update learned voiceprint centroid with genuine audio embeddings
        // and NEVER average vectors from incompatible model spaces (`dsp_v1` vs `wespeaker_v2`).
        if let Some((ref new_vec, ref incoming_model)) = resolved_embedding {
            self.merge_person_voiceprint_centroid(&person.id, new_vec, incoming_model)?;
        }

        // Check whether another participant cluster in this meeting already maps to the same person.
        // If so, automatically unify them into one participant + unified speaker_label so fragmented
        // clusters collapse cleanly into a single speaker turn stream.
        let other_existing: Option<(String, i64, Option<String>)> = {
            let conn = self.conn.lock();
            conn.query_row(
                "SELECT speaker_label, talk_time_ms, email FROM meeting_participants
                 WHERE meeting_id = ?1 AND person_id = ?2 AND speaker_label != ?3 AND is_self = 0
                 ORDER BY talk_time_ms DESC, speaker_label ASC
                 LIMIT 1",
                params![meeting_id, person.id, speaker_label],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?
        };

        if let Some((other_label, other_talk_ms, other_email)) = other_existing {
            let source_talk_ms: i64 = {
                let conn = self.conn.lock();
                conn.query_row(
                    "SELECT talk_time_ms FROM meeting_participants
                     WHERE meeting_id = ?1 AND speaker_label = ?2",
                    params![meeting_id, speaker_label],
                    |r| r.get(0),
                )
                .optional()?
                .unwrap_or(0)
            };
            let other_vp =
                self.get_meeting_participant_voiceprint_with_model(meeting_id, &other_label)?;
            let blended_vp = Self::blend_cluster_voiceprints(other_vp, resolved_embedding.clone());

            // Keep whichever speaker_label owns real talk time (so e.g. assigning `SPK_1` absorbs
            // a 0ms `CAL_1` calendar placeholder without churning live cluster labels).
            let (keep_label, drop_label) = if other_talk_ms == 0 && source_talk_ms > 0 {
                (speaker_label.to_string(), other_label)
            } else {
                (other_label, speaker_label.to_string())
            };

            // Save full pre-merge snapshot (segments, both participants, cluster voiceprints & person voiceprint)
            // so accidental auto-merges can be undone with 1 click.
            let _ = self.record_speaker_merge_snapshot(
                meeting_id,
                &drop_label,
                &keep_label,
                Some(&person.full_name),
                Some((person.id.as_str(), person_vp_before)),
            );

            let merged_talk_ms = other_talk_ms.saturating_add(source_talk_ms);
            let merged_email = person.email.clone().or(other_email);

            {
                let conn = self.conn.lock();
                conn.execute(
                    "UPDATE meeting_participants
                     SET display_name = ?3, person_id = ?4, email = COALESCE(email, ?5),
                         identification_source = 'manual', confidence = 0.99, talk_time_ms = ?6
                     WHERE meeting_id = ?1 AND speaker_label = ?2",
                    params![
                        meeting_id,
                        keep_label,
                        person.full_name,
                        person.id,
                        merged_email,
                        merged_talk_ms,
                    ],
                )?;
                conn.execute(
                    "UPDATE transcript_segments
                     SET speaker_label = ?3, speaker_name = ?4, person_id = ?5
                     WHERE meeting_id = ?1 AND (speaker_label = ?2 OR speaker_label = ?3)",
                    params![
                        meeting_id,
                        drop_label,
                        keep_label,
                        person.full_name,
                        person.id,
                    ],
                )?;
                conn.execute(
                    "DELETE FROM meeting_participants
                     WHERE meeting_id = ?1 AND speaker_label = ?2 AND is_self = 0",
                    params![meeting_id, drop_label],
                )?;
            }
            if let Some((ref vec, ref model)) = blended_vp {
                let _ = self.save_meeting_participant_voiceprint_with_model(
                    meeting_id,
                    &keep_label,
                    vec,
                    model,
                );
            }
        } else {
            let conn = self.conn.lock();
            conn.execute(
                "UPDATE meeting_participants
                 SET display_name = ?3, person_id = ?4, email = COALESCE(email, ?5),
                     identification_source = 'manual', confidence = 0.99
                 WHERE meeting_id = ?1 AND speaker_label = ?2",
                params![
                    meeting_id,
                    speaker_label,
                    person.full_name,
                    person.id,
                    person.email,
                ],
            )?;
            conn.execute(
                "UPDATE transcript_segments
                 SET speaker_name = ?3, person_id = ?4
                 WHERE meeting_id = ?1 AND speaker_label = ?2",
                params![meeting_id, speaker_label, person.full_name, person.id],
            )?;
        }

        Ok(self.get_person_by_id(&person.id)?.unwrap_or(person))
    }

    fn capture_person_voiceprint_snapshot(
        &self,
        person_id: &str,
    ) -> Result<Option<PersonVoiceprintRow>> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT voiceprint_blob, voiceprint_model, voiceprint_samples, voiceprint_confidence
             FROM persons WHERE id = ?1",
            params![person_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .map_err(Into::into)
    }

    fn record_speaker_merge_snapshot(
        &self,
        meeting_id: &str,
        source_label: &str,
        target_label: &str,
        target_display_override: Option<&str>,
        person_vp_before: Option<(&str, Option<PersonVoiceprintRow>)>,
    ) -> Result<Option<String>> {
        #[derive(serde::Serialize)]
        struct ParticipantSnapshot {
            speaker_label: String,
            display_name: String,
            person_id: Option<String>,
            email: Option<String>,
            is_self: bool,
            identification_source: String,
            confidence: f64,
            talk_time_ms: i64,
        }
        #[derive(serde::Serialize)]
        struct SegmentSnapshot {
            id: String,
            speaker_label: String,
            speaker_name: String,
            person_id: Option<String>,
        }

        let conn = self.conn.lock();
        let src_row: Option<(ParticipantSnapshot, Option<Vec<u8>>, Option<String>)> = conn
            .query_row(
                "SELECT speaker_label, display_name, person_id, email, is_self,
                        identification_source, confidence, talk_time_ms,
                        voiceprint_blob, voiceprint_model
                 FROM meeting_participants
                 WHERE meeting_id = ?1 AND speaker_label = ?2",
                params![meeting_id, source_label],
                |r| {
                    Ok((
                        ParticipantSnapshot {
                            speaker_label: r.get(0)?,
                            display_name: r.get(1)?,
                            person_id: r.get(2)?,
                            email: r.get(3)?,
                            is_self: r.get::<_, i64>(4)? != 0,
                            identification_source: r.get(5)?,
                            confidence: r.get(6)?,
                            talk_time_ms: r.get(7)?,
                        },
                        r.get(8)?,
                        r.get(9)?,
                    ))
                },
            )
            .optional()?;

        let tgt_row: Option<(ParticipantSnapshot, Option<Vec<u8>>, Option<String>)> = conn
            .query_row(
                "SELECT speaker_label, display_name, person_id, email, is_self,
                        identification_source, confidence, talk_time_ms,
                        voiceprint_blob, voiceprint_model
                 FROM meeting_participants
                 WHERE meeting_id = ?1 AND speaker_label = ?2",
                params![meeting_id, target_label],
                |r| {
                    Ok((
                        ParticipantSnapshot {
                            speaker_label: r.get(0)?,
                            display_name: r.get(1)?,
                            person_id: r.get(2)?,
                            email: r.get(3)?,
                            is_self: r.get::<_, i64>(4)? != 0,
                            identification_source: r.get(5)?,
                            confidence: r.get(6)?,
                            talk_time_ms: r.get(7)?,
                        },
                        r.get(8)?,
                        r.get(9)?,
                    ))
                },
            )
            .optional()?;

        let (
            Some((src_snap, src_vp_blob, src_vp_model)),
            Some((tgt_snap, tgt_vp_blob, tgt_vp_model)),
        ) = (src_row, tgt_row)
        else {
            return Ok(None);
        };

        let mut seg_stmt = conn.prepare(
            "SELECT id, speaker_label, speaker_name, person_id
             FROM transcript_segments
             WHERE meeting_id = ?1 AND (speaker_label = ?2 OR speaker_label = ?3)",
        )?;
        let seg_snaps: Vec<SegmentSnapshot> = seg_stmt
            .query_map(params![meeting_id, source_label, target_label], |r| {
                Ok(SegmentSnapshot {
                    id: r.get(0)?,
                    speaker_label: r.get(1)?,
                    speaker_name: r.get(2)?,
                    person_id: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(seg_stmt);

        let id = format!("mrg_{}", uuid::Uuid::new_v4().simple());
        let src_display = src_snap.display_name.clone();
        let tgt_display = target_display_override
            .map(|s| s.to_string())
            .unwrap_or_else(|| tgt_snap.display_name.clone());
        let src_json = serde_json::to_string(&src_snap)?;
        let tgt_json = serde_json::to_string(&tgt_snap)?;
        let segs_json = serde_json::to_string(&seg_snaps)?;

        let (target_pid, vp_existed, vp_blob, vp_model, vp_samples, vp_conf) =
            match person_vp_before {
                Some((pid, Some((blob, model, samples, conf)))) => (
                    Some(pid.to_string()),
                    1i64,
                    blob,
                    Some(model),
                    samples,
                    conf,
                ),
                Some((pid, None)) => (Some(pid.to_string()), 0i64, None, None, 0i64, 0.0f64),
                None => (None, 0i64, None, None, 0i64, 0.0f64),
            };

        conn.execute(
            "INSERT INTO speaker_merge_history (
                id, meeting_id, source_label, target_label,
                source_display_name, target_display_name,
                source_participant_json, target_participant_before_json,
                source_voiceprint_blob, source_voiceprint_model,
                target_voiceprint_before_blob, target_voiceprint_before_model,
                moved_segments_json,
                target_person_id, target_person_vp_existed,
                target_person_vp_before_blob, target_person_vp_before_model,
                target_person_vp_before_samples, target_person_vp_before_confidence,
                created_at
             ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10,
                ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20
             )",
            params![
                id,
                meeting_id,
                source_label,
                target_label,
                src_display,
                tgt_display,
                src_json,
                tgt_json,
                src_vp_blob,
                src_vp_model,
                tgt_vp_blob,
                tgt_vp_model,
                segs_json,
                target_pid,
                vp_existed,
                vp_blob,
                vp_model,
                vp_samples,
                vp_conf,
                Utc::now().to_rfc3339(),
            ],
        )?;

        Ok(Some(id))
    }

    pub fn list_speaker_merge_history(&self, meeting_id: &str) -> Result<Vec<SpeakerMergeRecord>> {
        #[derive(serde::Deserialize)]
        struct SegLite {
            speaker_label: String,
        }

        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, meeting_id, source_label, target_label,
                    source_display_name, target_display_name,
                    moved_segments_json, created_at
             FROM speaker_merge_history
             WHERE meeting_id = ?1
             ORDER BY created_at DESC, rowid DESC",
        )?;
        let rows = stmt
            .query_map(params![meeting_id], |r| {
                let src_label: String = r.get(2)?;
                let segs_json: String = r.get(6)?;
                let moved_count = serde_json::from_str::<Vec<SegLite>>(&segs_json)
                    .map(|v| v.iter().filter(|s| s.speaker_label == src_label).count())
                    .unwrap_or(0);
                Ok(SpeakerMergeRecord {
                    id: r.get(0)?,
                    meeting_id: r.get(1)?,
                    source_label: src_label,
                    target_label: r.get(3)?,
                    source_display_name: r.get(4)?,
                    target_display_name: r.get(5)?,
                    segment_count: moved_count,
                    created_at: parse_dt(&r.get::<_, String>(7)?),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Explicitly merges two detected speaker clusters in the same meeting (`source_label` -> `target_label`).
    /// Works for merging anonymous clusters (e.g. `SPK_2` -> `SPK_1`), merging into an identified person,
    /// or merging a falsely split remote cluster into `SELF` ("Ich"). Consolidates transcript segments,
    /// sums talk time, blends cluster voiceprints, trains the target person's voiceprint if linked,
    /// and saves a lossless undo snapshot in `speaker_merge_history`.
    pub fn merge_meeting_speakers(
        &self,
        meeting_id: &str,
        source_label: &str,
        target_label: &str,
    ) -> Result<Option<MeetingDetail>> {
        if source_label.trim().is_empty()
            || target_label.trim().is_empty()
            || source_label == target_label
            || source_label == "SELF"
        {
            return self.get_meeting_detail(meeting_id);
        }

        let (src_exists, src_talk_ms, src_email): (bool, i64, Option<String>) = {
            let conn = self.conn.lock();
            conn.query_row(
                "SELECT talk_time_ms, email FROM meeting_participants
                 WHERE meeting_id = ?1 AND speaker_label = ?2 AND is_self = 0",
                params![meeting_id, source_label],
                |r| Ok((true, r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .unwrap_or((false, 0, None))
        };
        if !src_exists {
            return self.get_meeting_detail(meeting_id);
        }

        let target_row: Option<(String, Option<String>, bool)> = {
            let conn = self.conn.lock();
            conn.query_row(
                "SELECT display_name, person_id, is_self FROM meeting_participants
                 WHERE meeting_id = ?1 AND speaker_label = ?2",
                params![meeting_id, target_label],
                |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? != 0)),
            )
            .optional()?
        };
        let Some((target_display_name, target_person_id, target_is_self)) = target_row else {
            return self.get_meeting_detail(meeting_id);
        };

        let src_vp =
            self.get_meeting_participant_voiceprint_with_model(meeting_id, source_label)?;
        let tgt_vp =
            self.get_meeting_participant_voiceprint_with_model(meeting_id, target_label)?;

        let person_vp_before = if !target_is_self {
            if let Some(ref pid) = target_person_id {
                Some((pid.as_str(), self.capture_person_voiceprint_snapshot(pid)?))
            } else {
                None
            }
        } else {
            None
        };

        // Record full lossless undo snapshot before mutating participants, segments, or person voiceprint.
        let _ = self.record_speaker_merge_snapshot(
            meeting_id,
            source_label,
            target_label,
            None,
            person_vp_before,
        );

        // If merging into an enrolled Person, teach their voiceprint profile the merged cluster's
        // acoustic centroid so future calls won't split their voice again.
        if !target_is_self {
            if let (Some(ref pid), Some((ref vec, ref model))) = (&target_person_id, &src_vp) {
                let _ = self.merge_person_voiceprint_centroid(pid, vec, model);
            }
        }

        let seg_speaker_name = if target_is_self {
            self.get_user_profile()
                .map(|p| p.display_name)
                .unwrap_or_else(|_| target_display_name.clone())
        } else {
            target_display_name.clone()
        };

        {
            let conn = self.conn.lock();
            conn.execute(
                "UPDATE meeting_participants
                 SET talk_time_ms = talk_time_ms + ?3,
                     email = COALESCE(email, ?4)
                 WHERE meeting_id = ?1 AND speaker_label = ?2",
                params![meeting_id, target_label, src_talk_ms, src_email],
            )?;
            conn.execute(
                "UPDATE transcript_segments
                 SET speaker_label = ?3, speaker_name = ?4, person_id = ?5
                 WHERE meeting_id = ?1 AND speaker_label = ?2",
                params![
                    meeting_id,
                    source_label,
                    target_label,
                    seg_speaker_name,
                    target_person_id,
                ],
            )?;
            conn.execute(
                "DELETE FROM meeting_participants
                 WHERE meeting_id = ?1 AND speaker_label = ?2 AND is_self = 0",
                params![meeting_id, source_label],
            )?;
        }

        if !target_is_self {
            if let Some((ref vec, ref model)) = Self::blend_cluster_voiceprints(tgt_vp, src_vp) {
                let _ = self.save_meeting_participant_voiceprint_with_model(
                    meeting_id,
                    target_label,
                    vec,
                    model,
                );
            }
        }

        self.get_meeting_detail(meeting_id)
    }

    /// Losslessly reverses a previous speaker merge (explicit or automatic), restoring the original
    /// speaker participant, transcript segment attributions, cluster voiceprints, and target person's
    /// pre-merge voiceprint centroid.
    pub fn undo_speaker_merge(
        &self,
        meeting_id: &str,
        merge_id: &str,
    ) -> Result<Option<MeetingDetail>> {
        #[derive(serde::Deserialize)]
        struct ParticipantSnapshot {
            speaker_label: String,
            display_name: String,
            person_id: Option<String>,
            email: Option<String>,
            is_self: bool,
            identification_source: String,
            confidence: f64,
            talk_time_ms: i64,
        }
        #[derive(serde::Deserialize)]
        struct SegmentSnapshot {
            id: String,
            speaker_label: String,
            speaker_name: String,
            person_id: Option<String>,
        }

        {
            type SpeakerMergeHistoryRow = (
                String,
                String,
                Option<Vec<u8>>,
                Option<String>,
                Option<Vec<u8>>,
                Option<String>,
                String,
                Option<String>,
                i64,
                Option<Vec<u8>>,
                Option<String>,
                i64,
                f64,
            );
            let conn = self.conn.lock();
            let row: Option<SpeakerMergeHistoryRow> = conn
                .query_row(
                    "SELECT source_participant_json, target_participant_before_json,
                            source_voiceprint_blob, source_voiceprint_model,
                            target_voiceprint_before_blob, target_voiceprint_before_model,
                            moved_segments_json,
                            target_person_id, target_person_vp_existed,
                            target_person_vp_before_blob, target_person_vp_before_model,
                            target_person_vp_before_samples, target_person_vp_before_confidence
                     FROM speaker_merge_history
                     WHERE id = ?1 AND meeting_id = ?2",
                    params![merge_id, meeting_id],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                            r.get(6)?,
                            r.get(7)?,
                            r.get(8)?,
                            r.get(9)?,
                            r.get(10)?,
                            r.get(11)?,
                            r.get(12)?,
                        ))
                    },
                )
                .optional()?;

            let Some((
                src_json,
                tgt_json,
                src_vp_blob,
                src_vp_model,
                tgt_vp_blob,
                tgt_vp_model,
                segs_json,
                target_pid,
                vp_existed,
                vp_blob,
                vp_model,
                vp_samples,
                vp_conf,
            )) = row
            else {
                drop(conn);
                return self.get_meeting_detail(meeting_id);
            };

            let src_snap: ParticipantSnapshot = serde_json::from_str(&src_json)?;
            let tgt_snap: ParticipantSnapshot = serde_json::from_str(&tgt_json)?;
            let seg_snaps: Vec<SegmentSnapshot> = serde_json::from_str(&segs_json)?;

            conn.execute(
                "INSERT OR REPLACE INTO meeting_participants (
                    meeting_id, speaker_label, display_name, person_id, email,
                    is_self, identification_source, confidence, talk_time_ms,
                    voiceprint_blob, voiceprint_model
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    meeting_id,
                    src_snap.speaker_label,
                    src_snap.display_name,
                    src_snap.person_id,
                    src_snap.email,
                    src_snap.is_self as i64,
                    src_snap.identification_source,
                    src_snap.confidence,
                    src_snap.talk_time_ms,
                    src_vp_blob,
                    src_vp_model.unwrap_or_else(|| VOICEPRINT_MODEL_DSP.to_string()),
                ],
            )?;

            conn.execute(
                "INSERT OR REPLACE INTO meeting_participants (
                    meeting_id, speaker_label, display_name, person_id, email,
                    is_self, identification_source, confidence, talk_time_ms,
                    voiceprint_blob, voiceprint_model
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    meeting_id,
                    tgt_snap.speaker_label,
                    tgt_snap.display_name,
                    tgt_snap.person_id,
                    tgt_snap.email,
                    tgt_snap.is_self as i64,
                    tgt_snap.identification_source,
                    tgt_snap.confidence,
                    tgt_snap.talk_time_ms,
                    tgt_vp_blob,
                    tgt_vp_model.unwrap_or_else(|| VOICEPRINT_MODEL_DSP.to_string()),
                ],
            )?;

            for seg in seg_snaps {
                conn.execute(
                    "UPDATE transcript_segments
                     SET speaker_label = ?3, speaker_name = ?4, person_id = ?5
                     WHERE id = ?1 AND meeting_id = ?2",
                    params![
                        seg.id,
                        meeting_id,
                        seg.speaker_label,
                        seg.speaker_name,
                        seg.person_id,
                    ],
                )?;
            }

            if vp_existed != 0 {
                if let Some(pid) = target_pid {
                    let _ = conn.execute(
                        "UPDATE persons
                         SET voiceprint_blob = ?2,
                             voiceprint_model = ?3,
                             voiceprint_samples = ?4,
                             voiceprint_confidence = ?5
                         WHERE id = ?1",
                        params![
                            pid,
                            vp_blob,
                            vp_model.unwrap_or_else(default_voiceprint_model),
                            vp_samples,
                            vp_conf,
                        ],
                    );
                }
            }

            conn.execute(
                "DELETE FROM speaker_merge_history WHERE id = ?1 AND meeting_id = ?2",
                params![merge_id, meeting_id],
            )?;
        }

        self.get_meeting_detail(meeting_id)
    }

    /// Reassigns ONLY the specified transcript segment IDs in a meeting to a different speaker/person
    /// (or `"SELF"`), without altering any stored voiceprints. Recalculates talk times for all
    /// participants in the meeting and prunes empty auto-clustered speakers that have 0 segments left.
    pub fn reassign_transcript_segments_speaker(
        &self,
        meeting_id: &str,
        segment_ids: &[String],
        person_name: Option<&str>,
        person_email: Option<&str>,
        company: Option<&str>,
        target_speaker_label: Option<&str>,
    ) -> Result<Option<MeetingDetail>> {
        if segment_ids.is_empty() {
            return self.get_meeting_detail(meeting_id);
        }

        let target_lbl_clean = target_speaker_label
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let person_name_clean = person_name.map(str::trim).filter(|s| !s.is_empty());

        let (resolved_label, resolved_name, resolved_person_id): (String, String, Option<String>) =
            if target_lbl_clean == Some("SELF") {
                let profile = self.get_user_profile()?;
                let display_name = if profile.display_name.trim().is_empty() {
                    "Ich".to_string()
                } else {
                    profile.display_name
                };
                {
                    let conn = self.conn.lock();
                    let exists: bool = conn
                        .query_row(
                            "SELECT EXISTS(SELECT 1 FROM meeting_participants WHERE meeting_id = ?1 AND speaker_label = 'SELF')",
                            params![meeting_id],
                            |r| r.get::<_, i64>(0),
                        )
                        .unwrap_or(0)
                        != 0;
                    if !exists {
                        conn.execute(
                            "INSERT INTO meeting_participants (
                                meeting_id, speaker_label, display_name, person_id, email,
                                is_self, identification_source, confidence, talk_time_ms
                             ) VALUES (?1, 'SELF', ?2, NULL, ?3, 1, 'mic_self', 1.0, 0)",
                            params![meeting_id, display_name, profile.email],
                        )?;
                    }
                }
                ("SELF".to_string(), display_name, None)
            } else if let Some(lbl) = target_lbl_clean {
                let existing: Option<(String, Option<String>)> = {
                    let conn = self.conn.lock();
                    conn.query_row(
                        "SELECT display_name, person_id FROM meeting_participants
                         WHERE meeting_id = ?1 AND speaker_label = ?2",
                        params![meeting_id, lbl],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?
                };
                let Some((disp, pid)) = existing else {
                    return self.get_meeting_detail(meeting_id);
                };
                (lbl.to_string(), disp, pid)
            } else if let Some(name) = person_name_clean {
                let clean_email = person_email.map(str::trim).filter(|s| !s.is_empty());
                let clean_company = company.map(str::trim).filter(|s| !s.is_empty());
                let existing_person = self.find_person_by_name_or_email(name, clean_email)?;
                let person = if let Some(mut p) = existing_person {
                    p.last_seen_at = Some(Utc::now());
                    if clean_email.is_some() && p.email.is_none() {
                        p.email = clean_email.map(|s| s.to_string());
                    }
                    if clean_company.is_some() && p.company.is_none() {
                        p.company = clean_company.map(|s| s.to_string());
                    }
                    self.upsert_person(&p)?;
                    p
                } else {
                    let p = Person {
                        id: format!("per_{}", uuid::Uuid::new_v4().simple()),
                        full_name: name.to_string(),
                        email: clean_email.map(|s| s.to_string()),
                        company: clean_company.map(|s| s.to_string()),
                        role_notes: "Aus Transkript-Abschnitt zugeordnet.".into(),
                        voiceprint_samples: 0,
                        voiceprint_confidence: 0.0,
                        voiceprint_model: default_voiceprint_model(),
                        meeting_count: 1,
                        open_commitments: vec![],
                        last_seen_at: Some(Utc::now()),
                    };
                    self.upsert_person(&p)?;
                    p
                };

                // Reuse existing participant label in this meeting for the same person if present;
                // otherwise create a fresh participant entry without touching any voiceprints.
                let existing_label: Option<String> = {
                    let conn = self.conn.lock();
                    conn.query_row(
                        "SELECT speaker_label FROM meeting_participants
                         WHERE meeting_id = ?1 AND person_id = ?2 AND is_self = 0
                         ORDER BY talk_time_ms DESC, speaker_label ASC
                         LIMIT 1",
                        params![meeting_id, person.id],
                        |r| r.get(0),
                    )
                    .optional()?
                };
                let label = if let Some(lbl) = existing_label {
                    lbl
                } else {
                    let new_lbl =
                        format!("SPK_M_{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
                    let conn = self.conn.lock();
                    conn.execute(
                        "INSERT INTO meeting_participants (
                            meeting_id, speaker_label, display_name, person_id, email,
                            is_self, identification_source, confidence, talk_time_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, 0, 'manual', 0.99, 0)",
                        params![
                            meeting_id,
                            new_lbl,
                            person.full_name,
                            person.id,
                            person.email,
                        ],
                    )?;
                    new_lbl
                };
                (label, person.full_name, Some(person.id))
            } else {
                return self.get_meeting_detail(meeting_id);
            };

        {
            let conn = self.conn.lock();
            for seg_id in segment_ids {
                conn.execute(
                    "UPDATE transcript_segments
                     SET speaker_label = ?3, speaker_name = ?4, person_id = ?5
                     WHERE id = ?1 AND meeting_id = ?2",
                    params![
                        seg_id,
                        meeting_id,
                        resolved_label,
                        resolved_name,
                        resolved_person_id,
                    ],
                )?;
            }

            // Recompute accurate talk_time_ms for all participants in this meeting
            let mut sum_stmt = conn.prepare(
                "SELECT speaker_label, COALESCE(SUM(MAX(0, end_ms - start_ms)), 0), COUNT(*)
                 FROM transcript_segments
                 WHERE meeting_id = ?1
                 GROUP BY speaker_label",
            )?;
            let mut stats: HashMap<String, (i64, i64)> = HashMap::new();
            let rows = sum_stmt.query_map(params![meeting_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })?;
            for r in rows.flatten() {
                stats.insert(r.0, (r.1, r.2));
            }
            drop(sum_stmt);

            let mut p_stmt = conn.prepare(
                "SELECT speaker_label, is_self, identification_source
                 FROM meeting_participants
                 WHERE meeting_id = ?1",
            )?;
            let parts: Vec<(String, bool, String)> = p_stmt
                .query_map(params![meeting_id], |r| {
                    Ok((r.get(0)?, r.get::<_, i64>(1)? != 0, r.get(2)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            drop(p_stmt);

            for (lbl, is_self, source) in parts {
                let (talk_ms, seg_count) = stats.get(&lbl).copied().unwrap_or((0, 0));
                if !is_self && seg_count == 0 && source == "unidentified_cluster" {
                    conn.execute(
                        "DELETE FROM meeting_participants
                         WHERE meeting_id = ?1 AND speaker_label = ?2 AND is_self = 0",
                        params![meeting_id, lbl],
                    )?;
                } else {
                    conn.execute(
                        "UPDATE meeting_participants
                         SET talk_time_ms = ?3
                         WHERE meeting_id = ?1 AND speaker_label = ?2",
                        params![meeting_id, lbl, talk_ms],
                    )?;
                }
            }
        }

        self.get_meeting_detail(meeting_id)
    }

    /// Clears a person's learned voiceprint embedding without deleting the person,
    /// their contact metadata, or any meeting/transcript history.
    pub fn reset_person_voiceprint(&self, person_id: &str) -> Result<Option<Person>> {
        {
            let conn = self.conn.lock();
            conn.execute(
                "UPDATE persons
                 SET voiceprint_blob = NULL,
                     voiceprint_samples = 0,
                     voiceprint_confidence = 0.0,
                     voiceprint_model = ?2
                 WHERE id = ?1",
                params![person_id, default_voiceprint_model()],
            )?;
        }
        self.get_person_by_id(person_id)
    }

    pub fn delete_person(&self, person_id: &str) -> Result<bool> {
        let conn = self.conn.lock();
        let _ = conn.execute(
            "UPDATE meeting_participants SET person_id = NULL WHERE person_id = ?1",
            params![person_id],
        );
        let _ = conn.execute(
            "UPDATE transcript_segments SET person_id = NULL WHERE person_id = ?1",
            params![person_id],
        );
        let affected = conn.execute("DELETE FROM persons WHERE id = ?1", params![person_id])?;
        Ok(affected > 0)
    }

    pub fn add_meeting_participant(
        &self,
        meeting_id: &str,
        display_name: &str,
        email: Option<&str>,
        company: Option<&str>,
        existing_person_id: Option<&str>,
    ) -> Result<Option<MeetingDetail>> {
        let clean_name = display_name.trim();
        if clean_name.is_empty() {
            return self.get_meeting_detail(meeting_id);
        }
        let clean_email = email
            .map(|e| e.trim())
            .filter(|e| !e.is_empty())
            .map(|e| e.to_string());
        let clean_company = company
            .map(|c| c.trim())
            .filter(|c| !c.is_empty())
            .map(|c| c.to_string());

        let matched = match existing_person_id {
            Some(pid) if !pid.trim().is_empty() => self.get_person_by_id(pid.trim())?,
            _ => None,
        };
        let matched = match matched {
            Some(p) => Some(p),
            None => self.find_person_by_name_or_email(clean_name, clean_email.as_deref())?,
        };

        let person = if let Some(mut p) = matched {
            p.last_seen_at = Some(Utc::now());
            if clean_email.is_some() && p.email.is_none() {
                p.email = clean_email.clone();
            }
            if clean_company.is_some() && p.company.is_none() {
                p.company = clean_company.clone();
            }
            self.upsert_person(&p)?;
            p
        } else {
            let p = Person {
                id: format!("per_{}", uuid::Uuid::new_v4().simple()),
                full_name: clean_name.to_string(),
                email: clean_email.clone(),
                company: clean_company.clone(),
                role_notes: "Manuell als Meeting-Teilnehmer hinzugefügt.".into(),
                voiceprint_samples: 0,
                voiceprint_confidence: 0.0,
                voiceprint_model: VOICEPRINT_MODEL_DSP.to_string(),
                meeting_count: 1,
                open_commitments: vec![],
                last_seen_at: Some(Utc::now()),
            };
            self.upsert_person(&p)?;
            p
        };

        let speaker_label = format!("MAN_{}", &person.id[..person.id.len().min(12)]);
        {
            let conn = self.conn.lock();
            conn.execute(
                "INSERT INTO meeting_participants (
                    meeting_id, speaker_label, display_name, person_id, email,
                    is_self, identification_source, confidence, talk_time_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, 0, 'manual', 1.0, 0)
                 ON CONFLICT(meeting_id, speaker_label) DO UPDATE SET
                    display_name = excluded.display_name,
                    person_id = excluded.person_id,
                    email = COALESCE(excluded.email, meeting_participants.email)",
                params![
                    meeting_id,
                    speaker_label,
                    person.full_name,
                    person.id,
                    person.email,
                ],
            )?;
        }
        self.get_meeting_detail(meeting_id)
    }

    pub fn remove_meeting_participant(
        &self,
        meeting_id: &str,
        speaker_label: &str,
    ) -> Result<Option<MeetingDetail>> {
        if speaker_label == "SELF" {
            return self.get_meeting_detail(meeting_id);
        }
        {
            let conn = self.conn.lock();
            conn.execute(
                "DELETE FROM meeting_participants WHERE meeting_id = ?1 AND speaker_label = ?2 AND is_self = 0",
                params![meeting_id, speaker_label],
            )?;
        }
        self.get_meeting_detail(meeting_id)
    }
}
