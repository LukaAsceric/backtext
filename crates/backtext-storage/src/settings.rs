use crate::recipe_schedules::{read_recipe_schedules, write_recipe_schedules};
use crate::search::{decode_f32_vec, delete_memory_docs_in_conn, encode_f32_vec};
use crate::{parse_dt, secrets, StorageEngine};
use anyhow::Result;
use backtext_core::*;
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashSet;

fn collapse_vocab_whitespace(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn normalize_vocabulary_source(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        "manual".to_string()
    } else {
        trimmed.to_string()
    }
}

fn latest_dt(a: Option<DateTime<Utc>>, b: Option<DateTime<Utc>>) -> Option<DateTime<Utc>> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.max(y)),
        (Some(x), None) => Some(x),
        (None, Some(y)) => Some(y),
        (None, None) => None,
    }
}

fn vocabulary_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<VocabularyEntry> {
    let misspellings_str: String = row
        .get::<_, Option<String>>(5)?
        .unwrap_or_else(|| "[]".to_string());
    let source = row
        .get::<_, Option<String>>(6)?
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "manual".to_string());
    let use_count = row.get::<_, Option<i64>>(7)?.unwrap_or(0).max(0) as u32;
    let last_used_at = row
        .get::<_, Option<String>>(8)?
        .filter(|s| !s.trim().is_empty())
        .map(|s| parse_dt(&s));
    Ok(VocabularyEntry {
        id: row.get(0)?,
        term: row.get(1)?,
        phonetic_hint: row.get(2)?,
        category: row.get(3)?,
        project_tag: row.get(4)?,
        misspellings: serde_json::from_str(&misspellings_str).unwrap_or_default(),
        source,
        use_count,
        last_used_at,
        created_at: parse_dt(&row.get::<_, String>(9)?),
    })
}

fn list_vocabulary_in_conn(conn: &rusqlite::Connection) -> Result<Vec<VocabularyEntry>> {
    let mut stmt = conn.prepare(
        "SELECT id, term, phonetic_hint, category, project_tag,
                misspellings_json, source, use_count, last_used_at, created_at
         FROM custom_vocabulary
         ORDER BY term ASC",
    )?;
    let items = stmt
        .query_map([], vocabulary_from_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(items)
}

fn get_vocabulary_by_id_in_conn(
    conn: &rusqlite::Connection,
    id: &str,
) -> Result<Option<VocabularyEntry>> {
    let opt = conn
        .query_row(
            "SELECT id, term, phonetic_hint, category, project_tag,
                    misspellings_json, source, use_count, last_used_at, created_at
             FROM custom_vocabulary
             WHERE id = ?1",
            params![id],
            vocabulary_from_row,
        )
        .optional()?;
    Ok(opt)
}

fn find_vocabulary_by_term_ci_in_conn(
    conn: &rusqlite::Connection,
    term: &str,
) -> Result<Option<VocabularyEntry>> {
    let trimmed = term.trim();
    let clean = collapse_vocab_whitespace(trimmed);
    if clean.is_empty() {
        return Ok(None);
    }
    let needle = clean.to_lowercase();
    let all = list_vocabulary_in_conn(conn)?;
    if let Some(exact) = all.iter().find(|e| e.term.trim() == trimmed) {
        return Ok(Some(exact.clone()));
    }
    if let Some(collapsed_exact) = all
        .iter()
        .find(|e| collapse_vocab_whitespace(&e.term) == clean)
    {
        return Ok(Some(collapsed_exact.clone()));
    }
    Ok(all
        .into_iter()
        .find(|e| collapse_vocab_whitespace(&e.term).to_lowercase() == needle))
}

impl StorageEngine {
    // -------------------------------------------------------------------------
    // User Profile, Vocabulary & Adaptive Personalization
    // -------------------------------------------------------------------------

    pub fn get_user_profile(&self) -> Result<UserProfile> {
        let conn = self.conn.lock();
        let opt = conn
            .query_row(
                "SELECT id, display_name, email, role, organization, ui_language,
                        preferred_output_language, writing_style, tone_instructions,
                        active_projects_json, self_voiceprint_blob, self_voiceprint_model,
                        auto_record_meetings, consent_reminder_enabled, retention_days,
                        meeting_content_width, updated_at
                 FROM user_profile LIMIT 1",
                [],
                |row| {
                    let projects_str: String = row.get(9)?;
                    let vp_blob: Option<Vec<u8>> = row.get(10)?;
                    let vp = vp_blob.map(|b| decode_f32_vec(&b));
                    let vp_model_raw: String = row
                        .get::<_, Option<String>>(11)?
                        .unwrap_or_else(default_voiceprint_model);
                    let vp_model = normalize_voiceprint_model(&vp_model_raw).to_string();
                    let width_raw: String = row
                        .get::<_, Option<String>>(15)?
                        .unwrap_or_else(|| "standard".to_string());
                    let width = match width_raw.as_str() {
                        "wide" | "full" => width_raw,
                        _ => "standard".to_string(),
                    };
                    Ok(UserProfile {
                        id: row.get(0)?,
                        display_name: row.get(1)?,
                        email: row.get(2)?,
                        role: row.get(3)?,
                        organization: row.get(4)?,
                        ui_language: Language::from_code(&row.get::<_, String>(5)?),
                        preferred_output_language: Language::from_code(&row.get::<_, String>(6)?),
                        writing_style: row.get(7)?,
                        tone_instructions: row.get(8)?,
                        active_projects: serde_json::from_str(&projects_str).unwrap_or_default(),
                        has_self_voiceprint: vp.as_ref().map(|v| !v.is_empty()).unwrap_or(false),
                        self_voiceprint_model: vp_model,
                        self_voiceprint: vp,
                        auto_record_meetings: row.get::<_, i64>(12)? != 0,
                        consent_reminder_enabled: row.get::<_, i64>(13)? != 0,
                        retention_days: row.get::<_, u32>(14)?,
                        meeting_content_width: width,
                        updated_at: parse_dt(&row.get::<_, String>(16)?),
                    })
                },
            )
            .optional()?;
        Ok(opt.unwrap_or_default())
    }

    pub fn save_user_profile(&self, profile: &UserProfile) -> Result<()> {
        let projects_json = serde_json::to_string(&profile.active_projects)?;
        let vp_blob = profile.self_voiceprint.as_ref().map(|v| encode_f32_vec(v));
        let vp_model = normalize_voiceprint_model(&profile.self_voiceprint_model);
        let width = match profile.meeting_content_width.as_str() {
            "wide" | "full" => profile.meeting_content_width.as_str(),
            _ => "standard",
        };
        let now_str = Utc::now().to_rfc3339();
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO user_profile (
                id, display_name, email, role, organization, ui_language,
                preferred_output_language, writing_style, tone_instructions,
                active_projects_json, self_voiceprint_blob, self_voiceprint_model,
                auto_record_meetings, consent_reminder_enabled, retention_days,
                meeting_content_width, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)
             ON CONFLICT(id) DO UPDATE SET
                display_name = excluded.display_name,
                email = excluded.email,
                role = excluded.role,
                organization = excluded.organization,
                ui_language = excluded.ui_language,
                preferred_output_language = excluded.preferred_output_language,
                writing_style = excluded.writing_style,
                tone_instructions = excluded.tone_instructions,
                active_projects_json = excluded.active_projects_json,
                self_voiceprint_blob = COALESCE(excluded.self_voiceprint_blob, user_profile.self_voiceprint_blob),
                self_voiceprint_model = CASE
                    WHEN excluded.self_voiceprint_blob IS NOT NULL THEN excluded.self_voiceprint_model
                    ELSE user_profile.self_voiceprint_model
                END,
                auto_record_meetings = excluded.auto_record_meetings,
                consent_reminder_enabled = excluded.consent_reminder_enabled,
                retention_days = excluded.retention_days,
                meeting_content_width = excluded.meeting_content_width,
                updated_at = excluded.updated_at",
            params![
                profile.id,
                profile.display_name,
                profile.email,
                profile.role,
                profile.organization,
                profile.ui_language.as_code(),
                profile.preferred_output_language.as_code(),
                profile.writing_style,
                profile.tone_instructions,
                projects_json,
                vp_blob,
                vp_model,
                profile.auto_record_meetings as i64,
                profile.consent_reminder_enabled as i64,
                profile.retention_days,
                width,
                now_str,
            ],
        )?;
        Ok(())
    }

    pub fn enroll_self_voiceprint(&self, _sample_phrase: &str) -> Result<UserProfile> {
        anyhow::bail!(
            "Biometric voiceprint enrollment requires real microphone audio (use calibrate_real_voiceprint / save_self_voiceprint_embedding_with_model)"
        )
    }

    pub fn list_vocabulary(&self) -> Result<Vec<VocabularyEntry>> {
        let conn = self.conn.lock();
        list_vocabulary_in_conn(&conn)
    }

    pub fn get_vocabulary_by_id(&self, id: &str) -> Result<Option<VocabularyEntry>> {
        let conn = self.conn.lock();
        get_vocabulary_by_id_in_conn(&conn, id)
    }

    pub fn find_vocabulary_by_term_ci(&self, term: &str) -> Result<Option<VocabularyEntry>> {
        let conn = self.conn.lock();
        find_vocabulary_by_term_ci_in_conn(&conn, term)
    }

    pub fn upsert_vocabulary(&self, entry: &VocabularyEntry) -> Result<()> {
        let clean_term = collapse_vocab_whitespace(&entry.term);
        if clean_term.is_empty() {
            anyhow::bail!("Vocabulary term must not be empty");
        }
        let clean_id = entry.id.trim();
        let incoming_source = normalize_vocabulary_source(&entry.source);
        let conn = self.conn.lock();
        let tx = conn.unchecked_transaction()?;

        if !clean_id.is_empty() {
            if let Some(existing) = get_vocabulary_by_id_in_conn(&tx, clean_id)? {
                if clean_term != existing.term {
                    let clean_lower = clean_term.to_lowercase();
                    if let Some(conflict) =
                        list_vocabulary_in_conn(&tx)?.into_iter().find(|other| {
                            other.id != existing.id
                                && collapse_vocab_whitespace(&other.term).to_lowercase()
                                    == clean_lower
                        })
                    {
                        anyhow::bail!(
                            "Begriff '{}' existiert bereits im Wörterbuch.",
                            conflict.term
                        );
                    }
                }
                let normalized_misspellings =
                    normalize_misspellings(&clean_term, &entry.misspellings);
                let misspellings_json = serde_json::to_string(&normalized_misspellings)?;
                let use_count = existing.use_count.max(entry.use_count);
                let last_used_at = latest_dt(existing.last_used_at, entry.last_used_at);
                tx.execute(
                    "UPDATE custom_vocabulary
                     SET term = ?2,
                         phonetic_hint = ?3,
                         category = ?4,
                         project_tag = ?5,
                         misspellings_json = ?6,
                         source = ?7,
                         use_count = ?8,
                         last_used_at = ?9
                     WHERE id = ?1",
                    params![
                        existing.id,
                        clean_term,
                        entry.phonetic_hint,
                        entry.category,
                        entry.project_tag,
                        misspellings_json,
                        incoming_source,
                        use_count as i64,
                        last_used_at.map(|d| d.to_rfc3339()),
                    ],
                )?;
                tx.commit()?;
                return Ok(());
            }
        }

        if let Some(existing) = find_vocabulary_by_term_ci_in_conn(&tx, &clean_term)? {
            let promoted_to_manual = existing.source != "manual" && incoming_source == "manual";
            let merged_term = if promoted_to_manual {
                clean_term.clone()
            } else {
                existing.term.clone()
            };
            let merged_source = if existing.source == "manual" || promoted_to_manual {
                "manual".to_string()
            } else {
                existing.source.clone()
            };
            let mut combined_misspellings = existing.misspellings.clone();
            combined_misspellings.extend(entry.misspellings.iter().cloned());
            let merged_misspellings = normalize_misspellings(&merged_term, &combined_misspellings);
            let misspellings_json = serde_json::to_string(&merged_misspellings)?;

            let prefer_existing_meta = incoming_source != "manual";
            let merged_phonetic = if prefer_existing_meta {
                existing
                    .phonetic_hint
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| entry.phonetic_hint.clone().filter(|s| !s.trim().is_empty()))
            } else {
                entry
                    .phonetic_hint
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| existing.phonetic_hint.filter(|s| !s.trim().is_empty()))
            };
            let merged_project = if prefer_existing_meta {
                existing
                    .project_tag
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| entry.project_tag.clone().filter(|s| !s.trim().is_empty()))
            } else {
                entry
                    .project_tag
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| existing.project_tag.filter(|s| !s.trim().is_empty()))
            };
            let merged_category = if (prefer_existing_meta || entry.category.trim().is_empty())
                && !existing.category.trim().is_empty()
            {
                existing.category
            } else {
                entry.category.clone()
            };
            let use_count = existing.use_count.max(entry.use_count);
            let last_used_at = latest_dt(existing.last_used_at, entry.last_used_at);

            tx.execute(
                "UPDATE custom_vocabulary
                 SET term = ?2,
                     phonetic_hint = ?3,
                     category = ?4,
                     project_tag = ?5,
                     misspellings_json = ?6,
                     source = ?7,
                     use_count = ?8,
                     last_used_at = ?9
                 WHERE id = ?1",
                params![
                    existing.id,
                    merged_term,
                    merged_phonetic,
                    merged_category,
                    merged_project,
                    misspellings_json,
                    merged_source,
                    use_count as i64,
                    last_used_at.map(|d| d.to_rfc3339()),
                ],
            )?;
            tx.commit()?;
            return Ok(());
        }

        if clean_id.is_empty() {
            anyhow::bail!("Vocabulary id must not be empty");
        }
        let current_count: i64 =
            tx.query_row("SELECT COUNT(*) FROM custom_vocabulary", [], |r| r.get(0))?;
        if current_count as usize >= MAX_VOCABULARY_ENTRIES {
            anyhow::bail!("Wörterbuch-Limit von {MAX_VOCABULARY_ENTRIES} Einträgen erreicht.");
        }

        let normalized_misspellings = normalize_misspellings(&clean_term, &entry.misspellings);
        let misspellings_json = serde_json::to_string(&normalized_misspellings)?;
        tx.execute(
            "INSERT INTO custom_vocabulary (
                id, term, phonetic_hint, category, project_tag,
                misspellings_json, source, use_count, last_used_at, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                clean_id,
                clean_term,
                entry.phonetic_hint,
                entry.category,
                entry.project_tag,
                misspellings_json,
                incoming_source,
                entry.use_count as i64,
                entry.last_used_at.map(|d| d.to_rfc3339()),
                entry.created_at.to_rfc3339(),
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn record_vocabulary_usage(&self, entry_ids: &[String]) -> Result<()> {
        if entry_ids.is_empty() {
            return Ok(());
        }
        let mut seen = HashSet::new();
        let unique_ids: Vec<&str> = entry_ids
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty() && seen.insert(*s))
            .collect();
        if unique_ids.is_empty() {
            return Ok(());
        }
        let now_str = Utc::now().to_rfc3339();
        let conn = self.conn.lock();
        let tx = conn.unchecked_transaction()?;
        {
            let mut stmt = tx.prepare_cached(
                "UPDATE custom_vocabulary
                 SET use_count = use_count + 1,
                     last_used_at = ?2
                 WHERE id = ?1",
            )?;
            for id in unique_ids {
                stmt.execute(params![id, now_str])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn remove_vocabulary_misspelling(&self, entry_id: &str, misspelling: &str) -> Result<bool> {
        let target = collapse_vocab_whitespace(misspelling).to_lowercase();
        if target.is_empty() {
            return Ok(false);
        }
        let conn = self.conn.lock();
        let tx = conn.unchecked_transaction()?;
        let Some(existing) = get_vocabulary_by_id_in_conn(&tx, entry_id)? else {
            return Ok(false);
        };
        let filtered: Vec<String> = existing
            .misspellings
            .iter()
            .filter(|m| collapse_vocab_whitespace(m).to_lowercase() != target)
            .cloned()
            .collect();
        if filtered.len() == existing.misspellings.len() {
            return Ok(false);
        }
        let misspellings_json = serde_json::to_string(&filtered)?;
        tx.execute(
            "UPDATE custom_vocabulary SET misspellings_json = ?2 WHERE id = ?1",
            params![entry_id, misspellings_json],
        )?;
        tx.commit()?;
        Ok(true)
    }

    pub fn delete_vocabulary(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute("DELETE FROM custom_vocabulary WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn list_learned_preferences(&self) -> Result<Vec<LearnedPreference>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, category, fact_text, confidence, source_ref, is_active, created_at
             FROM learned_preferences ORDER BY created_at DESC",
        )?;
        let items = stmt
            .query_map([], |row| {
                Ok(LearnedPreference {
                    id: row.get(0)?,
                    category: row.get(1)?,
                    fact_text: row.get(2)?,
                    confidence: row.get(3)?,
                    source_ref: row.get(4)?,
                    is_active: row.get::<_, i64>(5)? != 0,
                    created_at: parse_dt(&row.get::<_, String>(6)?),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(items)
    }

    pub fn upsert_learned_preference(&self, pref: &LearnedPreference) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO learned_preferences (id, category, fact_text, confidence, source_ref, is_active, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(id) DO UPDATE SET
                category = excluded.category,
                fact_text = excluded.fact_text,
                confidence = excluded.confidence,
                is_active = excluded.is_active",
            params![
                pref.id,
                pref.category,
                pref.fact_text,
                pref.confidence,
                pref.source_ref,
                pref.is_active as i64,
                pref.created_at.to_rfc3339()
            ],
        )?;
        Ok(())
    }

    pub fn toggle_learned_preference(&self, id: &str, is_active: bool) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE learned_preferences SET is_active = ?2 WHERE id = ?1",
            params![id, is_active as i64],
        )?;
        Ok(())
    }

    pub fn delete_learned_preference(&self, id: &str) -> Result<bool> {
        let conn = self.conn.lock();
        let affected =
            conn.execute("DELETE FROM learned_preferences WHERE id = ?1", params![id])?;
        Ok(affected > 0)
    }

    // -------------------------------------------------------------------------
    // Recipes & Chat Threads
    // -------------------------------------------------------------------------

    pub fn list_recipes(&self) -> Result<Vec<Recipe>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, slug, name_de, name_en, description_de, description_en,
                    icon_key, scope, prompt_template, preferred_model,
                    is_builtin, is_favorite, usage_count
             FROM recipes ORDER BY is_favorite DESC, usage_count DESC, slug ASC",
        )?;
        let items = stmt
            .query_map([], |row| {
                Ok(Recipe {
                    id: row.get(0)?,
                    slug: row.get(1)?,
                    name_de: row.get(2)?,
                    name_en: row.get(3)?,
                    description_de: row.get(4)?,
                    description_en: row.get(5)?,
                    icon_key: row.get(6)?,
                    scope: RecipeScope::from_str(&row.get::<_, String>(7)?),
                    prompt_template: row.get(8)?,
                    preferred_model: row.get(9)?,
                    is_builtin: row.get::<_, i64>(10)? != 0,
                    is_favorite: row.get::<_, i64>(11)? != 0,
                    usage_count: row.get::<_, i64>(12)? as u32,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(items)
    }

    pub fn upsert_recipe(&self, recipe: &Recipe) -> Result<()> {
        let slug = if recipe.slug.starts_with('/') {
            recipe.slug.clone()
        } else {
            format!("/{}", recipe.slug)
        };
        let conn = self.conn.lock();
        let updated = conn.execute(
            "UPDATE recipes
             SET slug = ?2,
                 name_de = ?3,
                 name_en = ?4,
                 description_de = ?5,
                 description_en = ?6,
                 icon_key = ?7,
                 scope = ?8,
                 prompt_template = ?9,
                 preferred_model = ?10,
                 is_favorite = ?11
             WHERE id = ?1",
            params![
                recipe.id,
                slug,
                recipe.name_de,
                recipe.name_en,
                recipe.description_de,
                recipe.description_en,
                recipe.icon_key,
                recipe.scope.as_str(),
                recipe.prompt_template,
                recipe.preferred_model,
                recipe.is_favorite as i64,
            ],
        )?;
        if updated == 0 {
            conn.execute(
                "INSERT INTO recipes (
                    id, slug, name_de, name_en, description_de, description_en,
                    icon_key, scope, prompt_template, preferred_model,
                    is_builtin, is_favorite, usage_count
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
                 ON CONFLICT(slug) DO UPDATE SET
                    name_de = excluded.name_de,
                    name_en = excluded.name_en,
                    description_de = excluded.description_de,
                    description_en = excluded.description_en,
                    icon_key = excluded.icon_key,
                    scope = excluded.scope,
                    prompt_template = excluded.prompt_template,
                    preferred_model = excluded.preferred_model,
                    is_favorite = excluded.is_favorite",
                params![
                    recipe.id,
                    slug,
                    recipe.name_de,
                    recipe.name_en,
                    recipe.description_de,
                    recipe.description_en,
                    recipe.icon_key,
                    recipe.scope.as_str(),
                    recipe.prompt_template,
                    recipe.preferred_model,
                    recipe.is_builtin as i64,
                    recipe.is_favorite as i64,
                    recipe.usage_count as i64,
                ],
            )?;
        }
        if recipe.scope == RecipeScope::SingleMeeting {
            disable_schedules_of_single_meeting_recipes(&conn)?;
        }
        Ok(())
    }

    pub fn increment_recipe_usage(&self, slug: &str) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE recipes SET usage_count = usage_count + 1 WHERE slug = ?1",
            params![slug],
        )?;
        Ok(())
    }

    pub fn delete_recipe(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock();
        let deleted = conn.execute(
            "DELETE FROM recipes WHERE id = ?1 AND is_builtin = 0",
            params![id],
        )?;
        if deleted > 0 {
            let mut schedules = read_recipe_schedules(&conn)?;
            schedules.retain(|s| s.recipe_id != id);
            write_recipe_schedules(&conn, &schedules)?;
        }
        Ok(())
    }

    pub fn insert_chat_message(&self, msg: &ChatMessage) -> Result<()> {
        let sources_json = serde_json::to_string(&msg.sources)?;
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO chat_messages (
                id, thread_id, meeting_id, role, content, recipe_slug, sources_json, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                msg.id,
                msg.thread_id,
                msg.meeting_id,
                msg.role,
                msg.content,
                msg.recipe_slug,
                sources_json,
                msg.created_at.to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn list_chat_messages(&self, thread_id: &str) -> Result<Vec<ChatMessage>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, thread_id, meeting_id, role, content, recipe_slug, sources_json, created_at
             FROM chat_messages WHERE thread_id = ?1 ORDER BY created_at ASC",
        )?;
        let msgs = stmt
            .query_map(params![thread_id], |row| {
                let src_str: String = row.get(6)?;
                Ok(ChatMessage {
                    id: row.get(0)?,
                    thread_id: row.get(1)?,
                    meeting_id: row.get(2)?,
                    role: row.get(3)?,
                    content: row.get(4)?,
                    recipe_slug: row.get(5)?,
                    sources: serde_json::from_str(&src_str).unwrap_or_default(),
                    created_at: parse_dt(&row.get::<_, String>(7)?),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(msgs)
    }

    pub fn list_chat_threads(&self, limit: usize) -> Result<Vec<ChatThreadSummary>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "WITH grouped AS (
                SELECT
                    thread_id,
                    MAX(meeting_id) AS meeting_id,
                    COUNT(*) AS msg_count,
                    MAX(created_at) AS last_at
                FROM chat_messages
                GROUP BY thread_id
             )
             SELECT
                g.thread_id,
                g.meeting_id,
                g.msg_count,
                g.last_at,
                (
                    SELECT u.content FROM chat_messages u
                    WHERE u.thread_id = g.thread_id AND u.role = 'user'
                    ORDER BY u.created_at ASC LIMIT 1
                ) AS first_user_msg,
                m.title AS meeting_title
             FROM grouped g
             LEFT JOIN meetings m ON m.id = g.meeting_id
             ORDER BY g.last_at DESC
             LIMIT ?1",
        )?;
        let rows = stmt
            .query_map(params![limit.max(1) as i64], |row| {
                let thread_id: String = row.get(0)?;
                let meeting_id: Option<String> = row.get(1)?;
                let msg_count: i64 = row.get(2)?;
                let last_at: String = row.get(3)?;
                let first_user_msg: Option<String> = row.get(4)?;
                let meeting_title: Option<String> = row.get(5)?;
                let raw_title = if let Some(mt) = meeting_title.filter(|s| !s.trim().is_empty()) {
                    mt
                } else if let Some(um) = first_user_msg.filter(|s| !s.trim().is_empty()) {
                    let clean: String = um.split_whitespace().collect::<Vec<_>>().join(" ");
                    if clean.chars().count() > 54 {
                        format!("{}…", clean.chars().take(54).collect::<String>())
                    } else {
                        clean
                    }
                } else if thread_id == "global:workspace" {
                    "Workspace".to_string()
                } else {
                    thread_id.clone()
                };
                Ok(ChatThreadSummary {
                    thread_id,
                    title: raw_title,
                    meeting_id,
                    message_count: msg_count.max(0) as usize,
                    last_message_at: parse_dt(&last_at),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn delete_chat_thread(&self, thread_id: &str) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "DELETE FROM chat_messages WHERE thread_id = ?1",
            params![thread_id],
        )?;
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Privacy Rules, MCP Policy, Audit Log & AI Provider Settings
    // -------------------------------------------------------------------------

    pub fn list_privacy_rules(&self) -> Result<Vec<PrivacyRule>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, kind, pattern, description, is_enabled, is_builtin
             FROM privacy_rules ORDER BY is_builtin DESC, id ASC",
        )?;
        let rules = stmt
            .query_map([], |row| {
                Ok(PrivacyRule {
                    id: row.get(0)?,
                    kind: row.get(1)?,
                    pattern: row.get(2)?,
                    description: row.get(3)?,
                    is_enabled: row.get::<_, i64>(4)? != 0,
                    is_builtin: row.get::<_, i64>(5)? != 0,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rules)
    }

    pub fn upsert_privacy_rule(&self, rule: &PrivacyRule) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO privacy_rules (id, kind, pattern, description, is_enabled, is_builtin)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET
                kind = excluded.kind,
                pattern = excluded.pattern,
                description = excluded.description,
                is_enabled = excluded.is_enabled",
            params![
                rule.id,
                rule.kind,
                rule.pattern,
                rule.description,
                rule.is_enabled as i64,
                rule.is_builtin as i64,
            ],
        )?;
        Ok(())
    }

    pub fn toggle_privacy_rule(&self, id: &str, is_enabled: bool) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE privacy_rules SET is_enabled = ?2 WHERE id = ?1",
            params![id, is_enabled as i64],
        )?;
        Ok(())
    }

    pub fn delete_privacy_rule(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "DELETE FROM privacy_rules WHERE id = ?1 AND is_builtin = 0",
            params![id],
        )?;
        Ok(())
    }

    pub fn get_privacy_shield_settings(&self) -> Result<PrivacyShieldSettings> {
        let conn = self.conn.lock();
        let opt: Option<String> = conn
            .query_row(
                "SELECT value_json FROM kv_settings WHERE key = 'privacy_shield_settings'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        let settings = match opt {
            Some(s) => match serde_json::from_str(&s) {
                Ok(parsed) => parsed,
                Err(err) => {
                    eprintln!("[backtext-storage] Failed to parse privacy_shield_settings JSON, using defaults: {err}");
                    PrivacyShieldSettings::default()
                }
            },
            None => PrivacyShieldSettings::default(),
        };
        Ok(settings)
    }

    pub fn save_privacy_shield_settings(&self, settings: &PrivacyShieldSettings) -> Result<()> {
        let val = serde_json::to_string(settings)?;
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO kv_settings (key, value_json, updated_at) VALUES ('privacy_shield_settings', ?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
            params![val, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn get_mcp_policy(&self) -> Result<McpGovernancePolicy> {
        let conn = self.conn.lock();
        let opt: Option<String> = conn
            .query_row(
                "SELECT value_json FROM kv_settings WHERE key = 'mcp_policy'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        let policy = match opt {
            Some(s) => match serde_json::from_str(&s) {
                Ok(parsed) => parsed,
                Err(err) => {
                    eprintln!("[backtext-storage] Corrupt mcp_policy JSON, failing closed: {err}");
                    McpGovernancePolicy::fail_closed()
                }
            },
            None => McpGovernancePolicy::default(),
        };
        Ok(policy)
    }

    pub fn save_mcp_policy(&self, policy: &McpGovernancePolicy) -> Result<()> {
        let val = serde_json::to_string(policy)?;
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO kv_settings (key, value_json, updated_at) VALUES ('mcp_policy', ?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
            params![val, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn get_ai_settings(&self) -> Result<AiProviderSettings> {
        let conn = self.conn.lock();
        let opt: Option<String> = conn
            .query_row(
                "SELECT value_json FROM kv_settings WHERE key = 'ai_settings'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        drop(conn);
        let mut settings: AiProviderSettings = match opt {
            Some(s) => match serde_json::from_str(&s) {
                Ok(parsed) => parsed,
                Err(err) => {
                    eprintln!("[backtext-storage] Failed to parse ai_settings JSON, using defaults: {err}");
                    AiProviderSettings::default()
                }
            },
            None => AiProviderSettings::default(),
        };
        if settings.stt_provider == "local_whisper" {
            settings.stt_provider = "local_nemotron".to_string();
        }
        if !matches!(
            settings.voice_typing_hud_detail.as_str(),
            "minimal" | "radial" | "detailed"
        ) {
            settings.voice_typing_hud_detail = "minimal".to_string();
        }
        if !matches!(
            settings.llm_reasoning_effort.as_str(),
            "default" | "low" | "medium" | "high"
        ) {
            settings.llm_reasoning_effort = "default".to_string();
        }
        if !matches!(
            settings.voice_typing_reasoning_effort.as_str(),
            "default" | "low" | "medium" | "high"
        ) {
            settings.voice_typing_reasoning_effort = "low".to_string();
        }
        if !matches!(
            settings.voice_typing_media_behavior.as_str(),
            "off" | "duck" | "mute"
        ) {
            settings.voice_typing_media_behavior = "duck".to_string();
        }
        if !matches!(
            settings.voice_typing_meeting_mute.as_str(),
            "off" | "during_dictation" | "stay_muted"
        ) {
            settings.voice_typing_meeting_mute = "during_dictation".to_string();
        }
        if settings.voice_typing_templates == legacy_v1_default_dictation_polish_templates() {
            settings.voice_typing_templates = default_dictation_polish_templates();
        }
        let legacy_prompt = settings.voice_typing_custom_prompt.trim().to_string();
        if !legacy_prompt.is_empty()
            && !settings
                .voice_typing_templates
                .iter()
                .any(|t| t.id == "custom" || t.prompt.trim() == legacy_prompt)
        {
            settings
                .voice_typing_templates
                .push(DictationPolishTemplate {
                    id: "custom".to_string(),
                    name: "Eigener".to_string(),
                    prompt: legacy_prompt,
                });
        }
        if settings.voice_typing_polish_style == "minimal"
            && !settings
                .voice_typing_templates
                .iter()
                .any(|t| t.id == "minimal")
        {
            settings.voice_typing_polish_style = settings
                .voice_typing_templates
                .first()
                .map(|t| t.id.clone())
                .unwrap_or_else(|| "clean".to_string());
        }
        if !matches!(
            settings.context_tasks_mode.as_str(),
            "hybrid" | "offline_only"
        ) {
            settings.context_tasks_mode = "hybrid".to_string();
        }
        if !matches!(
            settings.context_tasks_strictness.as_str(),
            "very_strict" | "balanced"
        ) {
            settings.context_tasks_strictness = "very_strict".to_string();
        }
        settings
            .context_tasks_sources
            .retain(|s| matches!(s.as_str(), "email" | "chat" | "issue" | "doc" | "dictation"));
        if settings.context_tasks_sources.is_empty() {
            settings.context_tasks_sources = default_context_tasks_sources();
        }
        settings.openai_api_key_set = self.secrets.has_secret(secrets::KEY_OPENAI);
        settings.anthropic_api_key_set = self.secrets.has_secret(secrets::KEY_ANTHROPIC);
        settings.gemini_api_key_set = self.secrets.has_secret(secrets::KEY_GEMINI);
        settings.openrouter_api_key_set = self.secrets.has_secret(secrets::KEY_OPENROUTER);
        settings.primalabs_api_key_set = self.secrets.has_secret(secrets::KEY_PRIMALABS);
        settings.deepgram_api_key_set = self.secrets.has_secret(secrets::KEY_DEEPGRAM);
        settings.groq_api_key_set = self.secrets.has_secret(secrets::KEY_GROQ);
        settings.connected_llm_providers = COMPAT_LLM_PROVIDERS
            .iter()
            .filter(|p| self.secrets.has_secret(&p.secret_key()))
            .map(|p| p.id.to_string())
            .collect();
        let main_provider = settings.llm_provider.clone();
        let effective = |own: &str| match own.trim() {
            "" | "same" => main_provider.clone(),
            other => other.to_string(),
        };
        let chat_provider = effective(&settings.chat_llm_provider);
        let dictation_provider = effective(&settings.voice_typing_llm_provider);
        for (provider, model) in [
            (&main_provider, &mut settings.llm_model),
            (&chat_provider, &mut settings.chat_llm_model),
            (&dictation_provider, &mut settings.voice_typing_llm_model),
        ] {
            if let Some(next) = replacement_for_retired_model(provider, model) {
                *model = next.to_string();
            }
        }
        settings.custom_llm_endpoints.retain_mut(|ep| {
            ep.id = ep.id.trim().to_string();
            ep.name = ep.name.trim().to_string();
            ep.base_url = ep.base_url.trim().trim_end_matches('/').to_string();
            ep.api_format = normalize_custom_llm_api_format(&ep.api_format).to_string();
            ep.default_model = ep.default_model.trim().to_string();
            if ep.id.is_empty() || ep.base_url.is_empty() {
                return false;
            }
            ep.api_key_set = self
                .secrets
                .has_secret(&secrets::custom_llm_secret_key(&ep.id));
            true
        });
        Ok(settings)
    }

    pub fn save_ai_settings(&self, settings: &AiProviderSettings) -> Result<()> {
        let val = serde_json::to_string(settings)?;
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO kv_settings (key, value_json, updated_at) VALUES ('ai_settings', ?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
            params![val, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn save_self_voiceprint_embedding(&self, embedding: &[f32]) -> Result<UserProfile> {
        self.save_self_voiceprint_embedding_with_model(embedding, VOICEPRINT_MODEL_DSP)
    }

    pub fn save_self_voiceprint_embedding_with_model(
        &self,
        embedding: &[f32],
        model: &str,
    ) -> Result<UserProfile> {
        let mut profile = self.get_user_profile()?;
        let mut normalized = embedding.to_vec();
        l2_normalize(&mut normalized);
        profile.self_voiceprint = Some(normalized);
        profile.self_voiceprint_model = normalize_voiceprint_model(model).to_string();
        profile.has_self_voiceprint = true;
        self.save_user_profile(&profile)?;
        self.get_user_profile()
    }

    pub fn has_demo_data(&self) -> Result<bool> {
        let conn = self.conn.lock();
        let cnt: i64 = conn.query_row(
            "SELECT COUNT(*) FROM meetings WHERE id IN ('mtg_arch_sync', 'mtg_upcoming_velox', 'mtg_arch_sync_prev')",
            [],
            |r| r.get(0),
        )?;
        Ok(cnt > 0)
    }

    /// Removes the initial demo dataset while preserving user profile, recipes, templates, vocabulary, and privacy rules.
    pub fn clear_demo_data(&self) -> Result<usize> {
        let conn = self.conn.lock();
        let tx = conn.unchecked_transaction()?;
        let mut demo_doc_ids: Vec<String> = vec![
            "meeting:mtg_arch_sync".into(),
            "meeting:mtg_upcoming_velox".into(),
            "meeting:mtg_arch_sync_prev".into(),
            "episode:ep_mcp_spec".into(),
            "episode:ep_recipes_design".into(),
            "snapshot:snap_1".into(),
            "snapshot:snap_2".into(),
            "clipboard:clip_1".into(),
            "clipboard:clip_2".into(),
        ];
        {
            let mut s1 = tx.prepare(
                "SELECT 'transcript:' || id FROM transcript_segments
                 WHERE meeting_id IN ('mtg_arch_sync', 'mtg_upcoming_velox', 'mtg_arch_sync_prev')",
            )?;
            demo_doc_ids.extend(
                s1.query_map([], |r| r.get::<_, String>(0))?
                    .filter_map(|r| r.ok()),
            );

            let mut s2 = tx.prepare(
                "SELECT 'screenshare:' || id FROM screenshare_frames
                 WHERE meeting_id IN ('mtg_arch_sync', 'mtg_upcoming_velox', 'mtg_arch_sync_prev')",
            )?;
            demo_doc_ids.extend(
                s2.query_map([], |r| r.get::<_, String>(0))?
                    .filter_map(|r| r.ok()),
            );
        }
        delete_memory_docs_in_conn(&tx, &demo_doc_ids)?;

        let mut removed = 0;
        for sql in [
            "DELETE FROM transcript_segments WHERE meeting_id IN ('mtg_arch_sync', 'mtg_upcoming_velox', 'mtg_arch_sync_prev')",
            "DELETE FROM screenshare_frames WHERE meeting_id IN ('mtg_arch_sync', 'mtg_upcoming_velox', 'mtg_arch_sync_prev')",
            "DELETE FROM meeting_participants WHERE meeting_id IN ('mtg_arch_sync', 'mtg_upcoming_velox', 'mtg_arch_sync_prev')",
            "DELETE FROM meeting_folder_links WHERE meeting_id IN ('mtg_arch_sync', 'mtg_upcoming_velox', 'mtg_arch_sync_prev')",
            "DELETE FROM meeting_note_revisions WHERE meeting_id IN ('mtg_arch_sync', 'mtg_upcoming_velox', 'mtg_arch_sync_prev')",
            "DELETE FROM speaker_merge_history WHERE meeting_id IN ('mtg_arch_sync', 'mtg_upcoming_velox', 'mtg_arch_sync_prev')",
            "DELETE FROM chat_messages WHERE meeting_id IN ('mtg_arch_sync', 'mtg_upcoming_velox', 'mtg_arch_sync_prev') OR thread_id IN ('meeting:mtg_arch_sync', 'meeting:mtg_upcoming_velox', 'meeting:mtg_arch_sync_prev')",
            "DELETE FROM meetings WHERE id IN ('mtg_arch_sync', 'mtg_upcoming_velox', 'mtg_arch_sync_prev')",
            "DELETE FROM meeting_folders WHERE id IN ('fld_product', 'fld_customers')",
            "DELETE FROM persons WHERE id IN ('per_anna', 'per_markus', 'per_clara')",
            "DELETE FROM context_episodes WHERE id IN ('ep_mcp_spec', 'ep_recipes_design')",
            "DELETE FROM context_snapshots WHERE id IN ('snap_1', 'snap_2')",
            "DELETE FROM clipboard_items WHERE id IN ('clip_1', 'clip_2')",
            "DELETE FROM learned_preferences WHERE id IN ('lp_1', 'lp_2', 'lp_3')",
        ] {
            removed += tx.execute(sql, [])?;
        }
        tx.execute(
            "INSERT INTO kv_settings (key, value_json, updated_at) VALUES ('demo_cleared', 'true', ?1)
             ON CONFLICT(key) DO UPDATE SET value_json = 'true', updated_at = excluded.updated_at",
            params![Utc::now().to_rfc3339()],
        )?;
        tx.commit()?;
        Ok(removed)
    }

    pub fn get_usage_stats_state(&self) -> Result<UsageStatsState> {
        read_usage_stats_state(&self.conn.lock())
    }

    /// Reads, changes and writes the state under one lock, so that a finished ping and the
    /// off switch cannot overwrite each other.
    pub fn update_usage_stats_state(
        &self,
        change: impl FnOnce(&mut UsageStatsState),
    ) -> Result<UsageStatsState> {
        let conn = self.conn.lock();
        let mut state = read_usage_stats_state(&conn)?;
        change(&mut state);
        conn.execute(
            "INSERT INTO kv_settings (key, value_json, updated_at) VALUES ('usage_stats', ?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
            params![serde_json::to_string(&state)?, Utc::now().to_rfc3339()],
        )?;
        Ok(state)
    }

    /// Company logos are loaded from the companies' own websites. On unless the user turns it off.
    pub fn get_company_logos_enabled(&self) -> Result<bool> {
        let conn = self.conn.lock();
        let raw: Option<String> = conn
            .query_row(
                "SELECT value_json FROM kv_settings WHERE key = 'company_logos_enabled'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        Ok(raw.as_deref() != Some("false"))
    }

    pub fn set_company_logos_enabled(&self, enabled: bool) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO kv_settings (key, value_json, updated_at) VALUES ('company_logos_enabled', ?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
            params![enabled.to_string(), Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn get_hide_dock_icon(&self) -> Result<bool> {
        let conn = self.conn.lock();
        let raw: Option<String> = conn
            .query_row(
                "SELECT value_json FROM kv_settings WHERE key = 'hide_dock_icon'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        Ok(raw
            .as_deref()
            .and_then(|s| serde_json::from_str::<bool>(s).ok())
            .unwrap_or(false))
    }

    pub fn set_hide_dock_icon(&self, hidden: bool) -> Result<()> {
        let conn = self.conn.lock();
        let val = if hidden { "true" } else { "false" };
        conn.execute(
            "INSERT INTO kv_settings (key, value_json, updated_at) VALUES ('hide_dock_icon', ?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
            params![val, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }
}

/// A recipe for one meeting cannot run on a schedule, as nobody chooses the meeting. Looked up
/// in the table, because saving may keep the id of an older recipe with the same slug.
fn disable_schedules_of_single_meeting_recipes(conn: &Connection) -> Result<()> {
    let ids = conn
        .prepare("SELECT id FROM recipes WHERE scope = ?1")?
        .query_map(params![RecipeScope::SingleMeeting.as_str()], |row| {
            row.get(0)
        })?
        .collect::<rusqlite::Result<HashSet<String>>>()?;
    let mut schedules = read_recipe_schedules(conn)?;
    let mut changed = false;
    for s in schedules.iter_mut().filter(|s| s.enabled) {
        if ids.contains(&s.recipe_id) {
            s.enabled = false;
            changed = true;
        }
    }
    if changed {
        write_recipe_schedules(conn, &schedules)?;
    }
    Ok(())
}

fn read_usage_stats_state(conn: &Connection) -> Result<UsageStatsState> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT value_json FROM kv_settings WHERE key = 'usage_stats'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    // An unreadable value must not silently switch counting back on.
    raw.map_or_else(
        || Ok(UsageStatsState::default()),
        |s| Ok(serde_json::from_str(&s)?),
    )
}
