use anyhow::Result;
use backtext_core::*;
use backtext_storage::{normalize_domain_from_url, StorageEngine};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

/// Curated macOS apps always surfaced in the Privacy Shield list so users can
/// toggle sensitive or everyday apps immediately, even before first observation.
const CURATED_MAC_APPS: &[(&str, &str, &str)] = &[
    ("1Password", "com.1password.1password", "security"),
    ("Bitwarden", "com.bitwarden.desktop", "security"),
    (
        "Schlüsselbundverwaltung",
        "com.apple.keychainaccess",
        "security",
    ),
    ("Safari", "com.apple.Safari", "browser"),
    ("Google Chrome", "com.google.Chrome", "browser"),
    ("Arc", "company.thebrowser.Browser", "browser"),
    ("Finder", "com.apple.finder", "system"),
    ("Mail", "com.apple.mail", "communication"),
    ("Nachrichten", "com.apple.MobileSMS", "communication"),
    ("WhatsApp", "net.whatsapp.WhatsApp", "communication"),
    ("Slack", "com.tinyspeck.slackmacgap", "communication"),
    ("Microsoft Teams", "com.microsoft.teams2", "communication"),
    ("Zoom", "us.zoom.xos", "communication"),
    ("Cursor", "com.todesktop.230313mzl4w4u92", "dev"),
    ("Visual Studio Code", "com.microsoft.VSCode", "dev"),
    ("Terminal", "com.apple.Terminal", "dev"),
    ("Notion", "notion.id", "productivity"),
    ("Linear", "com.linear", "productivity"),
    ("Figma", "com.figma.Desktop", "productivity"),
    ("Notizen", "com.apple.Notes", "productivity"),
    ("Kalender", "com.apple.iCal", "productivity"),
];

const CURATED_WEBSITES: &[(&str, &str)] = &[
    ("sparkasse.de", "Online-Banking"),
    ("ing.de", "Online-Banking"),
    ("n26.com", "Online-Banking"),
    ("paypal.com", "Zahlungsdienst"),
    ("stripe.com", "Zahlungs-Dashboard"),
    ("web.whatsapp.com", "Privater Messenger"),
    ("mail.google.com", "Webmail"),
    ("github.com", "Code & Repositories"),
    ("linear.app", "Issue Tracking"),
    ("notion.so", "Dokumente & Wiki"),
    ("docs.google.com", "Dokumente"),
    ("calendar.google.com", "Kalender"),
];

fn app_pattern_matches(pattern_list: &str, name: &str, bundle_id: &str) -> bool {
    let name_low = name.trim().to_lowercase();
    let bundle_low = bundle_id.trim().to_lowercase();
    for raw in pattern_list.split([',', '|']) {
        let cleaned = raw.trim().trim_matches('*').to_lowercase();
        if cleaned.is_empty() {
            continue;
        }
        if (!bundle_low.is_empty() && (bundle_low == cleaned || bundle_low.contains(&cleaned)))
            || (!name_low.is_empty() && (name_low == cleaned || name_low.contains(&cleaned)))
        {
            return true;
        }
    }
    false
}

fn domain_pattern_matches(pattern_list: &str, domain: &str) -> bool {
    let dom_low = domain.trim().to_lowercase();
    for raw in pattern_list.split([',', '|']) {
        let cleaned = raw.trim().trim_matches('*').to_lowercase();
        if cleaned.is_empty() {
            continue;
        }
        if dom_low == cleaned || dom_low.contains(&cleaned) || cleaned.contains(&dom_low) {
            return true;
        }
    }
    false
}

fn read_plist_string_key(plist_xml: &str, key_name: &str) -> Option<String> {
    let needle = format!("<key>{key_name}</key>");
    let idx = plist_xml.find(&needle)?;
    let rest = &plist_xml[idx + needle.len()..];
    let s_start = rest.find("<string>")?;
    let after = &rest[s_start + 8..];
    let s_end = after.find("</string>")?;
    let val = after[..s_end].trim();
    if val.is_empty() {
        None
    } else {
        Some(val.to_string())
    }
}

/// Scans standard macOS Application directories to surface real installed desktop apps
/// alongside observed context apps. Fast & non-blocking (~10ms).
fn discover_installed_apps() -> Vec<(String, String, String)> {
    let mut found = Vec::new();
    if !cfg!(target_os = "macos") {
        return found;
    }

    let mut dirs = vec![
        PathBuf::from("/Applications"),
        PathBuf::from("/System/Applications"),
    ];
    if let Ok(home) = std::env::var("HOME") {
        dirs.push(PathBuf::from(home).join("Applications"));
    }

    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("app") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let mut app_name = stem.trim().to_string();
            if app_name.is_empty() || app_name.eq_ignore_ascii_case("backtext") {
                continue;
            }
            let mut bundle_id = String::new();
            let plist_path = path.join("Contents").join("Info.plist");
            if let Ok(bytes) = std::fs::read(&plist_path) {
                if !bytes.starts_with(b"bplist") {
                    if let Ok(xml) = std::str::from_utf8(&bytes) {
                        if let Some(bid) = read_plist_string_key(xml, "CFBundleIdentifier") {
                            bundle_id = bid;
                        }
                        if let Some(disp) = read_plist_string_key(xml, "CFBundleDisplayName")
                            .or_else(|| read_plist_string_key(xml, "CFBundleName"))
                        {
                            if disp.len() >= 2 && disp.len() <= 48 {
                                app_name = disp;
                            }
                        }
                    }
                }
            }
            if bundle_id.is_empty() {
                bundle_id = format!(
                    "app.{}",
                    app_name
                        .to_lowercase()
                        .replace(|c: char| !c.is_alphanumeric(), "")
                );
            }
            found.push((app_name, bundle_id, "installed".to_string()));
        }
    }
    found
}

fn infer_app_category(name: &str, bundle_id: &str) -> &'static str {
    let low = format!("{name} {bundle_id}").to_lowercase();
    if low.contains("1password")
        || low.contains("bitwarden")
        || low.contains("keychain")
        || low.contains("schlüsselbund")
        || low.contains("keepass")
    {
        "security"
    } else if low.contains("safari")
        || low.contains("chrome")
        || low.contains("arc")
        || low.contains("firefox")
        || low.contains("brave")
        || low.contains("edge")
        || low.contains("dia")
    {
        "browser"
    } else if low.contains("whatsapp")
        || low.contains("slack")
        || low.contains("mail")
        || low.contains("messages")
        || low.contains("nachrichten")
        || low.contains("teams")
        || low.contains("zoom")
        || low.contains("signal")
        || low.contains("telegram")
        || low.contains("discord")
    {
        "communication"
    } else if low.contains("cursor")
        || low.contains("vscode")
        || low.contains("code")
        || low.contains("xcode")
        || low.contains("terminal")
        || low.contains("iterm")
        || low.contains("warp")
        || low.contains("ghostty")
        || low.contains("zed")
    {
        "dev"
    } else if low.contains("finder") || low.contains("system") {
        "system"
    } else {
        "productivity"
    }
}

pub fn build_privacy_shield_state(storage: &StorageEngine) -> Result<PrivacyShieldState> {
    let settings = storage.get_privacy_shield_settings()?;
    let rules = storage.list_privacy_rules()?;
    let (seen_apps, seen_domains) = storage.list_seen_context_apps_and_domains()?;

    let app_rules: Vec<&PrivacyRule> = rules.iter().filter(|r| r.kind == "app_bundle").collect();
    let domain_rules: Vec<&PrivacyRule> = rules
        .iter()
        .filter(|r| r.kind == "domain_pattern")
        .collect();
    let window_rules: Vec<PrivacyRule> = rules
        .iter()
        .filter(|r| r.kind == "window_title")
        .cloned()
        .collect();

    let only_included = settings.capture_mode == "only_included";

    // --- Merge Apps (Installed + Observed + Curated + Custom Rules + Included list) ---
    let mut app_map: HashMap<String, PrivacyAppEntry> = HashMap::new();
    let mut app_order: Vec<String> = Vec::new();

    #[allow(clippy::too_many_arguments)]
    fn insert_or_merge_app(
        app_map: &mut HashMap<String, PrivacyAppEntry>,
        app_order: &mut Vec<String>,
        name: String,
        bundle_id: String,
        category: String,
        seen_in_context: bool,
        is_custom: bool,
        rule_id: Option<String>,
    ) {
        let clean_name = name.trim().to_string();
        if clean_name.is_empty() || clean_name.eq_ignore_ascii_case("backtext") {
            return;
        }
        let key = clean_name.to_lowercase();
        let bundle_low = bundle_id.trim().to_lowercase();
        let existing_key = if app_map.contains_key(&key) {
            Some(key.clone())
        } else if !bundle_low.is_empty() {
            app_map
                .iter()
                .find(|(_, v)| {
                    !v.bundle_id.is_empty() && v.bundle_id.trim().to_lowercase() == bundle_low
                })
                .map(|(k, _)| k.clone())
        } else {
            None
        };
        if let Some(ek) = existing_key {
            if let Some(existing) = app_map.get_mut(&ek) {
                existing.seen_in_context |= seen_in_context;
                if existing.bundle_id.is_empty() && !bundle_id.is_empty() {
                    existing.bundle_id = bundle_id;
                }
                if existing.rule_id.is_none() && rule_id.is_some() {
                    existing.rule_id = rule_id;
                }
                return;
            }
        }
        app_order.push(key.clone());
        app_map.insert(
            key.clone(),
            PrivacyAppEntry {
                id: format!("app_{}", key.replace(|c: char| !c.is_alphanumeric(), "_")),
                name: clean_name,
                bundle_id,
                category,
                seen_in_context,
                included: true,
                is_custom,
                rule_id,
            },
        );
    }

    // 1. Observed context apps first (highest signal for the user)
    for (name, bid) in &seen_apps {
        let cat = infer_app_category(name, bid).to_string();
        insert_or_merge_app(
            &mut app_map,
            &mut app_order,
            name.clone(),
            bid.clone(),
            cat,
            true,
            false,
            None,
        );
    }

    // 2. Installed macOS apps
    for (name, bid, _) in discover_installed_apps() {
        let cat = infer_app_category(&name, &bid).to_string();
        insert_or_merge_app(
            &mut app_map,
            &mut app_order,
            name,
            bid,
            cat,
            false,
            false,
            None,
        );
    }

    // 3. Curated macOS baseline apps
    for &(name, bid, cat) in CURATED_MAC_APPS {
        insert_or_merge_app(
            &mut app_map,
            &mut app_order,
            name.to_string(),
            bid.to_string(),
            cat.to_string(),
            false,
            false,
            None,
        );
    }

    // 4. Any custom or builtin app_bundle rules not yet represented
    for rule in &app_rules {
        let already = app_map
            .values()
            .any(|a| app_pattern_matches(&rule.pattern, &a.name, &a.bundle_id));
        if !already {
            let label = if !rule.description.trim().is_empty()
                && !rule
                    .description
                    .to_lowercase()
                    .contains("benutzerdefinierte")
                && !rule.description.to_lowercase().contains("ausgeschlossen")
            {
                rule.description.trim().to_string()
            } else {
                rule.pattern
                    .split('.')
                    .next_back()
                    .unwrap_or(&rule.pattern)
                    .to_string()
            };
            let cat = infer_app_category(&label, &rule.pattern).to_string();
            insert_or_merge_app(
                &mut app_map,
                &mut app_order,
                label,
                rule.pattern.clone(),
                cat,
                false,
                !rule.is_builtin,
                Some(rule.id.clone()),
            );
        }
    }

    // 5. Any explicitly included apps from settings not yet represented
    for inc in &settings.included_apps {
        let already = app_map
            .values()
            .any(|a| app_pattern_matches(inc, &a.name, &a.bundle_id));
        if !already {
            let cat = infer_app_category(inc, inc).to_string();
            insert_or_merge_app(
                &mut app_map,
                &mut app_order,
                inc.clone(),
                inc.clone(),
                cat,
                false,
                true,
                None,
            );
        }
    }

    // Compute exact `included` flag & attach matching custom rule_id
    let mut apps: Vec<PrivacyAppEntry> = app_order
        .into_iter()
        .filter_map(|k| app_map.remove(&k))
        .collect();

    for app in &mut apps {
        let matching_rule = app_rules
            .iter()
            .find(|r| app_pattern_matches(&r.pattern, &app.name, &app.bundle_id));
        if app.rule_id.is_none() {
            if let Some(r) = matching_rule {
                if !r.is_builtin {
                    app.rule_id = Some(r.id.clone());
                }
            }
        }
        if only_included {
            app.included = settings
                .included_apps
                .iter()
                .any(|inc| app_pattern_matches(inc, &app.name, &app.bundle_id));
        } else {
            let blocked = app_rules.iter().any(|r| {
                r.is_enabled && app_pattern_matches(&r.pattern, &app.name, &app.bundle_id)
            });
            app.included = !blocked;
        }
    }

    // Sort cleanly: observed/excluded/included cleanly ordered alphabetically with observed apps near top
    apps.sort_by(|a, b| {
        b.seen_in_context
            .cmp(&a.seen_in_context)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });

    // --- Merge Websites (Observed URLs + Curated + Custom domain rules + Included list) ---
    let mut site_map: HashMap<String, PrivacyWebsiteEntry> = HashMap::new();
    let mut site_order: Vec<String> = Vec::new();

    let mut register_site = |domain: String,
                             description: String,
                             seen_in_context: bool,
                             is_custom: bool,
                             rule_id: Option<String>| {
        let clean = domain
            .trim()
            .to_lowercase()
            .trim_matches(|c: char| c == '*' || c == '.')
            .to_string();
        if clean.is_empty() {
            return;
        }
        if let Some(existing) = site_map.get_mut(&clean) {
            existing.seen_in_context |= seen_in_context;
            if existing.description.is_empty() && !description.is_empty() {
                existing.description = description;
            }
            if existing.rule_id.is_none() && rule_id.is_some() {
                existing.rule_id = rule_id;
            }
            return;
        }
        site_order.push(clean.clone());
        site_map.insert(
            clean.clone(),
            PrivacyWebsiteEntry {
                id: format!(
                    "site_{}",
                    clean.replace(|c: char| !c.is_alphanumeric(), "_")
                ),
                domain: clean,
                description,
                seen_in_context,
                included: true,
                is_custom,
                rule_id,
            },
        );
    };

    for dom in &seen_domains {
        register_site(
            dom.clone(),
            "Im Browser besucht".to_string(),
            true,
            false,
            None,
        );
    }
    for &(dom, desc) in CURATED_WEBSITES {
        register_site(dom.to_string(), desc.to_string(), false, false, None);
    }
    for rule in &domain_rules {
        for raw_part in rule.pattern.split([',', '|']) {
            let cleaned = raw_part
                .trim()
                .trim_matches('*')
                .trim_matches('.')
                .to_lowercase();
            // Strip path suffixes like `stripe.com/settings` -> `stripe.com`
            let host = cleaned.split('/').next().unwrap_or(&cleaned);
            if host.contains('.') && host.len() >= 4 {
                register_site(
                    host.to_string(),
                    rule.description.clone(),
                    false,
                    !rule.is_builtin,
                    if rule.is_builtin {
                        None
                    } else {
                        Some(rule.id.clone())
                    },
                );
            }
        }
    }
    for dom in &settings.included_domains {
        let normalized = normalize_domain_from_url(dom).unwrap_or_else(|| dom.to_lowercase());
        register_site(
            normalized,
            "Benutzerdefinierte Website".to_string(),
            false,
            true,
            None,
        );
    }

    let mut websites: Vec<PrivacyWebsiteEntry> = site_order
        .into_iter()
        .filter_map(|k| site_map.remove(&k))
        .collect();

    for site in &mut websites {
        if only_included {
            let blocked_by_rule = domain_rules
                .iter()
                .any(|r| r.is_enabled && domain_pattern_matches(&r.pattern, &site.domain));
            let in_allow = settings
                .included_domains
                .iter()
                .any(|d| domain_pattern_matches(d, &site.domain));
            site.included = if settings.included_domains.is_empty() {
                !blocked_by_rule
            } else {
                in_allow && !blocked_by_rule
            };
        } else {
            let blocked = domain_rules
                .iter()
                .any(|r| r.is_enabled && domain_pattern_matches(&r.pattern, &site.domain));
            site.included = !blocked;
        }
    }

    websites.sort_by(|a, b| {
        b.seen_in_context
            .cmp(&a.seen_in_context)
            .then_with(|| a.domain.cmp(&b.domain))
    });

    Ok(PrivacyShieldState {
        settings,
        apps,
        websites,
        window_rules,
    })
}

pub fn set_privacy_app_included(
    storage: &StorageEngine,
    name: &str,
    bundle_id: &str,
    included: bool,
) -> Result<PrivacyShieldState> {
    let mut settings = storage.get_privacy_shield_settings()?;
    let rules = storage.list_privacy_rules()?;
    let identifier = if !bundle_id.trim().is_empty() {
        bundle_id.trim()
    } else {
        name.trim()
    };

    if settings.capture_mode == "only_included" {
        if included {
            if !settings
                .included_apps
                .iter()
                .any(|inc| app_pattern_matches(inc, name, bundle_id))
            {
                settings.included_apps.push(identifier.to_string());
            }
            // Also ensure no conflicting exclusion rule stays enabled
            for rule in rules.iter().filter(|r| {
                r.kind == "app_bundle"
                    && r.is_enabled
                    && app_pattern_matches(&r.pattern, name, bundle_id)
            }) {
                storage.toggle_privacy_rule(&rule.id, false)?;
            }
        } else {
            settings
                .included_apps
                .retain(|inc| !app_pattern_matches(inc, name, bundle_id));
        }
        storage.save_privacy_shield_settings(&settings)?;
    } else {
        // Default blocklist mode (`all_except_excluded`)
        let matching: Vec<&PrivacyRule> = rules
            .iter()
            .filter(|r| r.kind == "app_bundle" && app_pattern_matches(&r.pattern, name, bundle_id))
            .collect();
        if included {
            for r in matching {
                storage.toggle_privacy_rule(&r.id, false)?;
            }
        } else if let Some(first) = matching.first() {
            storage.toggle_privacy_rule(&first.id, true)?;
        } else if !identifier.is_empty() {
            storage.upsert_privacy_rule(&PrivacyRule {
                id: format!("priv_app_{}", uuid::Uuid::new_v4().simple()),
                kind: "app_bundle".to_string(),
                pattern: identifier.to_string(),
                description: format!("{} ausschließen", name.trim()),
                is_enabled: true,
                is_builtin: false,
            })?;
        }
    }

    build_privacy_shield_state(storage)
}

pub fn set_privacy_website_included(
    storage: &StorageEngine,
    domain: &str,
    included: bool,
) -> Result<PrivacyShieldState> {
    let clean_dom =
        normalize_domain_from_url(domain).unwrap_or_else(|| domain.trim().to_lowercase());
    if clean_dom.is_empty() {
        return build_privacy_shield_state(storage);
    }

    let mut settings = storage.get_privacy_shield_settings()?;
    let rules = storage.list_privacy_rules()?;

    if settings.capture_mode == "only_included" {
        if included {
            if !settings
                .included_domains
                .iter()
                .any(|d| domain_pattern_matches(d, &clean_dom))
            {
                settings.included_domains.push(clean_dom.clone());
            }
            disable_domain_in_rules(storage, &rules, &clean_dom)?;
        } else {
            // If allowlist was empty (all non-blocked allowed), explicitly add a block rule too
            if settings.included_domains.is_empty() {
                storage.upsert_privacy_rule(&PrivacyRule {
                    id: format!("priv_dom_{}", uuid::Uuid::new_v4().simple()),
                    kind: "domain_pattern".to_string(),
                    pattern: format!("*{clean_dom}*"),
                    description: format!("{clean_dom} ausschließen"),
                    is_enabled: true,
                    is_builtin: false,
                })?;
            } else {
                settings
                    .included_domains
                    .retain(|d| !domain_pattern_matches(d, &clean_dom));
            }
        }
        storage.save_privacy_shield_settings(&settings)?;
    } else {
        // Default blocklist mode
        if included {
            disable_domain_in_rules(storage, &rules, &clean_dom)?;
        } else {
            let exact_rule = rules.iter().find(|r| {
                r.kind == "domain_pattern"
                    && !r.pattern.contains(',')
                    && !r.pattern.contains('|')
                    && domain_pattern_matches(&r.pattern, &clean_dom)
            });
            if let Some(r) = exact_rule {
                storage.toggle_privacy_rule(&r.id, true)?;
            } else {
                // Check if already covered by an active multi-domain rule
                let already_blocked = rules.iter().any(|r| {
                    r.kind == "domain_pattern"
                        && r.is_enabled
                        && domain_pattern_matches(&r.pattern, &clean_dom)
                });
                if !already_blocked {
                    storage.upsert_privacy_rule(&PrivacyRule {
                        id: format!("priv_dom_{}", uuid::Uuid::new_v4().simple()),
                        kind: "domain_pattern".to_string(),
                        pattern: format!("*{clean_dom}*"),
                        description: format!("{clean_dom} ausschließen"),
                        is_enabled: true,
                        is_builtin: false,
                    })?;
                }
            }
        }
    }

    build_privacy_shield_state(storage)
}

/// Disables a single domain across `domain_pattern` rules; if matched inside a comma-separated
/// rule (like the built-in banking rule), removes only that single token so other domains remain protected!
fn disable_domain_in_rules(
    storage: &StorageEngine,
    rules: &[PrivacyRule],
    clean_dom: &str,
) -> Result<()> {
    for rule in rules.iter().filter(|r| {
        r.kind == "domain_pattern" && r.is_enabled && domain_pattern_matches(&r.pattern, clean_dom)
    }) {
        let parts: Vec<&str> = rule
            .pattern
            .split([',', '|'])
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect();
        if parts.len() > 1 {
            let remaining: Vec<&str> = parts
                .into_iter()
                .filter(|p| !domain_pattern_matches(p, clean_dom))
                .collect();
            if remaining.is_empty() {
                storage.toggle_privacy_rule(&rule.id, false)?;
            } else {
                let mut updated = rule.clone();
                updated.pattern = remaining.join(", ");
                storage.upsert_privacy_rule(&updated)?;
            }
        } else {
            storage.toggle_privacy_rule(&rule.id, false)?;
        }
    }
    Ok(())
}

pub fn add_privacy_app(
    storage: &StorageEngine,
    name: &str,
    bundle_id: Option<&str>,
    included: bool,
) -> Result<PrivacyShieldState> {
    let clean_name = name.trim();
    if clean_name.is_empty() {
        return build_privacy_shield_state(storage);
    }
    let bid = bundle_id
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or(clean_name);

    let settings = storage.get_privacy_shield_settings()?;
    if settings.capture_mode == "only_included" {
        if included {
            return set_privacy_app_included(storage, clean_name, bid, true);
        }
        // Add as disabled/excluded custom rule so it shows in the list
        storage.upsert_privacy_rule(&PrivacyRule {
            id: format!("priv_app_{}", uuid::Uuid::new_v4().simple()),
            kind: "app_bundle".to_string(),
            pattern: bid.to_string(),
            description: clean_name.to_string(),
            is_enabled: true,
            is_builtin: false,
        })?;
    } else {
        storage.upsert_privacy_rule(&PrivacyRule {
            id: format!("priv_app_{}", uuid::Uuid::new_v4().simple()),
            kind: "app_bundle".to_string(),
            pattern: bid.to_string(),
            description: clean_name.to_string(),
            is_enabled: !included,
            is_builtin: false,
        })?;
    }
    build_privacy_shield_state(storage)
}

pub fn add_privacy_website(
    storage: &StorageEngine,
    domain: &str,
    included: bool,
) -> Result<PrivacyShieldState> {
    let clean_dom =
        normalize_domain_from_url(domain).unwrap_or_else(|| domain.trim().to_lowercase());
    if clean_dom.is_empty() {
        return build_privacy_shield_state(storage);
    }
    let settings = storage.get_privacy_shield_settings()?;
    if settings.capture_mode == "only_included" && included {
        return set_privacy_website_included(storage, &clean_dom, true);
    }
    storage.upsert_privacy_rule(&PrivacyRule {
        id: format!("priv_dom_{}", uuid::Uuid::new_v4().simple()),
        kind: "domain_pattern".to_string(),
        pattern: format!("*{clean_dom}*"),
        description: clean_dom,
        is_enabled: !included,
        is_builtin: false,
    })?;
    build_privacy_shield_state(storage)
}

pub fn remove_privacy_custom_item(
    storage: &StorageEngine,
    kind: &str,
    rule_id: Option<&str>,
    identifier: &str,
) -> Result<PrivacyShieldState> {
    if let Some(rid) = rule_id.filter(|s| !s.trim().is_empty()) {
        storage.delete_privacy_rule(rid)?;
    }
    let mut settings = storage.get_privacy_shield_settings()?;
    let id_clean = identifier.trim();
    if !id_clean.is_empty() {
        if kind == "app" {
            let seen: HashSet<String> = settings
                .included_apps
                .iter()
                .filter(|x| !x.eq_ignore_ascii_case(id_clean))
                .cloned()
                .collect();
            settings.included_apps = seen.into_iter().collect();
        } else if kind == "website" {
            settings
                .included_domains
                .retain(|x| !domain_pattern_matches(x, id_clean));
        }
        storage.save_privacy_shield_settings(&settings)?;
    }
    build_privacy_shield_state(storage)
}
