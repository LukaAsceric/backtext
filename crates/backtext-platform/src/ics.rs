use crate::traits::{CalendarAttendee, CalendarMeetingEvent};
use anyhow::{bail, Result};
use chrono::{DateTime, Duration, NaiveDateTime, TimeZone, Utc};
use std::net::{IpAddr, SocketAddr};

const MAX_ICS_BYTES: usize = 10 * 1024 * 1024; // 10 MiB

/// Returns true iff `ip` is a publicly routable IP address (blocks loopback, private, link-local,
/// CGNAT, unspecified, multicast, documentation, and ULA ranges to prevent SSRF).
fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            let is_cgnat = o[0] == 100 && (o[1] & 0xc0) == 64;
            let is_benchmark = o[0] == 198 && (o[1] == 18 || o[1] == 19);
            let is_ietf_protocol = o[0] == 192 && o[1] == 0 && o[2] == 0;
            !v4.is_loopback()
                && !v4.is_private()
                && !v4.is_link_local()
                && !v4.is_unspecified()
                && !v4.is_broadcast()
                && !v4.is_multicast()
                && !v4.is_documentation()
                && !is_cgnat
                && !is_benchmark
                && !is_ietf_protocol
                && o[0] != 0
        }
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_public_ip(IpAddr::V4(mapped));
            }
            let first = v6.segments()[0];
            let is_ula = (first & 0xfe00) == 0xfc00;
            let is_link_local = (first & 0xffc0) == 0xfe80;
            !v6.is_loopback()
                && !v6.is_unspecified()
                && !v6.is_multicast()
                && !is_ula
                && !is_link_local
        }
    }
}

/// Validates a remote calendar subscription URL (`https://` or `webcal://` -> `https://`)
/// and blocks localhost / `.local` / `.internal` / private IP literals against SSRF.
pub fn validate_ics_url(raw: &str) -> Result<reqwest::Url> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("Kalender-URL darf nicht leer sein.");
    }
    let normalized = if trimmed
        .get(..9)
        .map(|s| s.eq_ignore_ascii_case("webcal://"))
        .unwrap_or(false)
    {
        format!("https://{}", &trimmed[9..])
    } else {
        trimmed.to_string()
    };

    let url = reqwest::Url::parse(&normalized)
        .map_err(|e| anyhow::anyhow!("Ungültige Kalender-URL: {e}"))?;
    if url.scheme() != "https" {
        bail!("Nur https:// oder webcal:// Kalender-URLs sind erlaubt.");
    }

    let Some(host_str) = url.host_str() else {
        bail!("Kalender-URL enthält keinen Hostnamen.");
    };
    let host_lower = host_str.trim_end_matches('.').to_lowercase();
    if host_lower == "localhost"
        || host_lower.ends_with(".localhost")
        || host_lower.ends_with(".local")
        || host_lower.ends_with(".internal")
    {
        bail!("Lokale Hostnamen ({host_lower}) sind für Kalender-Feeds nicht erlaubt.");
    }

    if let Ok(ip) = host_lower
        .trim_start_matches('[')
        .trim_end_matches(']')
        .parse::<IpAddr>()
    {
        if !is_public_ip(ip) {
            bail!("Private oder lokale IP-Adresse ({ip}) ist für Kalender-Feeds nicht erlaubt.");
        }
    }

    Ok(url)
}

/// Fetches and parses a remote RFC 5545 `.ics` calendar URL (Google Calendar, Outlook, Apple iCloud).
pub async fn fetch_and_parse_ics_url(url: &str) -> Result<Vec<CalendarMeetingEvent>> {
    let parsed = validate_ics_url(url)?;
    let host = parsed
        .host_str()
        .ok_or_else(|| anyhow::anyhow!("Kalender-URL enthält keinen Hostnamen."))?
        .to_string();
    let port = parsed.port_or_known_default().unwrap_or(443);

    // Pre-resolve DNS and validate all resolved IPs, then pin them in reqwest to prevent TOCTOU DNS rebinding.
    let resolved: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), port))
        .await
        .map_err(|e| anyhow::anyhow!("DNS-Auflösung für {host} fehlgeschlagen: {e}"))?
        .collect();
    if resolved.is_empty() {
        bail!("Keine IP-Adresse für {host} gefunden.");
    }
    for addr in &resolved {
        if !is_public_ip(addr.ip()) {
            bail!(
                "Kalender-Feed {host} löst auf nicht-öffentliche IP {} auf.",
                addr.ip()
            );
        }
    }

    let redirect_policy = reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 5 {
            return attempt.error("Zu viele HTTP-Weiterleitungen für Kalender-Feed.");
        }
        match validate_ics_url(attempt.url().as_str()) {
            Ok(_) => attempt.follow(),
            Err(err) => attempt.error(format!("Unsichere Weiterleitung blockiert: {err}")),
        }
    });

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .redirect(redirect_policy)
        .resolve_to_addrs(&host, &resolved)
        .build()?;

    let mut resp = client.get(parsed).send().await?.error_for_status()?;
    if let Some(len) = resp.content_length() {
        if len > MAX_ICS_BYTES as u64 {
            bail!("Kalender-Feed überschreitet das Größenlimit von 10 MiB.");
        }
    }
    let mut raw_bytes = Vec::new();
    while let Some(chunk) = resp.chunk().await? {
        if raw_bytes.len().saturating_add(chunk.len()) > MAX_ICS_BYTES {
            bail!("Kalender-Feed überschreitet das Größenlimit von 10 MiB.");
        }
        raw_bytes.extend_from_slice(&chunk);
    }
    let body = String::from_utf8_lossy(&raw_bytes);
    Ok(parse_ics_events(&body, Utc::now()))
}

fn unescape_ics_text(val: &str) -> String {
    let mut out = String::with_capacity(val.len());
    let mut chars = val.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.peek().copied() {
                Some('\\') => {
                    chars.next();
                    out.push('\\');
                }
                Some(',') => {
                    chars.next();
                    out.push(',');
                }
                Some(';') => {
                    chars.next();
                    out.push(';');
                }
                Some('n') | Some('N') => {
                    chars.next();
                    out.push(' ');
                }
                _ => out.push(ch),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn unescape_ics_multiline(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.peek() {
                Some('\\') => {
                    chars.next();
                    out.push('\\');
                }
                Some(',') => {
                    chars.next();
                    out.push(',');
                }
                Some(';') => {
                    chars.next();
                    out.push(';');
                }
                Some('n') | Some('N') => {
                    chars.next();
                    out.push('\n');
                }
                _ => out.push(ch),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Parses RFC 5545 `VEVENT` blocks into `CalendarMeetingEvent` items within `[-1h, +48h]`.
pub fn parse_ics_events(raw_ics: &str, now: DateTime<Utc>) -> Vec<CalendarMeetingEvent> {
    // Unfold RFC 5545 continuation lines (CRLF + space/tab)
    let unfolded = raw_ics
        .replace("\r\n ", "")
        .replace("\r\n\t", "")
        .replace("\n ", "")
        .replace("\n\t", "");

    let mut events = Vec::new();
    let mut in_event = false;
    let mut uid = String::new();
    let mut summary = String::new();
    let mut dtstart: Option<DateTime<Utc>> = None;
    let mut dtend: Option<DateTime<Utc>> = None;
    let mut location = String::new();
    let mut description = String::new();
    let mut attendees: Vec<CalendarAttendee> = Vec::new();

    for line in unfolded.lines() {
        let trimmed = line.trim();
        if trimmed == "BEGIN:VEVENT" {
            in_event = true;
            uid.clear();
            summary.clear();
            dtstart = None;
            dtend = None;
            location.clear();
            description.clear();
            attendees.clear();
            continue;
        }
        if trimmed == "END:VEVENT" && in_event {
            in_event = false;
            if let Some(start) = dtstart {
                let end = dtend.unwrap_or_else(|| start + Duration::minutes(45));
                if end >= now - Duration::hours(1) && start <= now + Duration::hours(48) {
                    let clean_location = unescape_ics_text(&location);
                    let clean_location_opt = if clean_location.trim().is_empty() {
                        None
                    } else {
                        Some(clean_location.trim().to_string())
                    };
                    let clean_desc = unescape_ics_multiline(&description);
                    let clean_desc_opt = if clean_desc.trim().is_empty() {
                        None
                    } else {
                        Some(clean_desc.trim().to_string())
                    };
                    let conf_url =
                        extract_conference_link(&format!("{clean_location} {clean_desc}"));
                    events.push(CalendarMeetingEvent {
                        event_id: if uid.is_empty() {
                            format!("ics_{}_{}", summary, start.timestamp())
                        } else {
                            uid.clone()
                        },
                        title: if summary.is_empty() {
                            "Kalender-Meeting".into()
                        } else {
                            unescape_ics_text(&summary)
                        },
                        starts_at: start,
                        ends_at: end,
                        conference_url: conf_url,
                        attendees: attendees.clone(),
                        description: clean_desc_opt,
                        location: clean_location_opt,
                    });
                }
            }
            continue;
        }
        if !in_event {
            continue;
        }

        if let Some((key_part, value)) = trimmed.split_once(':') {
            let key_upper = key_part.split(';').next().unwrap_or("").to_uppercase();
            match key_upper.as_str() {
                "UID" => uid = value.to_string(),
                "SUMMARY" => summary = value.to_string(),
                "LOCATION" => location = value.to_string(),
                "DESCRIPTION" => description = value.to_string(),
                "DTSTART" => dtstart = parse_ics_datetime(value),
                "DTEND" => dtend = parse_ics_datetime(value),
                "ATTENDEE" => {
                    let email = value
                        .trim_start_matches("mailto:")
                        .trim_start_matches("MAILTO:")
                        .trim()
                        .to_string();
                    let cn = key_part
                        .split(';')
                        .find_map(|p| {
                            p.strip_prefix("CN=")
                                .or_else(|| p.strip_prefix("cn="))
                                .map(|s| s.trim_matches('"').to_string())
                        })
                        .unwrap_or_else(|| email.clone());
                    if !email.is_empty() {
                        attendees.push(CalendarAttendee { name: cn, email });
                    }
                }
                _ => {}
            }
        }
    }

    events.sort_by_key(|e| e.starts_at);
    events
}

fn parse_ics_datetime(val: &str) -> Option<DateTime<Utc>> {
    let clean = val.trim();
    if let Ok(dt) = DateTime::parse_from_rfc3339(clean) {
        return Some(dt.with_timezone(&Utc));
    }
    let prefix = clean.get(..15)?;
    if clean.ends_with('Z') && clean.len() >= 16 {
        if let Ok(naive) = NaiveDateTime::parse_from_str(prefix, "%Y%m%dT%H%M%S") {
            return Some(Utc.from_utc_datetime(&naive));
        }
    }
    if let Ok(naive) = NaiveDateTime::parse_from_str(prefix, "%Y%m%dT%H%M%S") {
        return Some(Utc.from_utc_datetime(&naive));
    }
    None
}

fn extract_conference_link(text: &str) -> Option<String> {
    for token in text.split_whitespace() {
        let cleaned = token.trim_matches(|c| c == '<' || c == '>' || c == '"' || c == ')');
        if cleaned.contains("meet.google.com/")
            || cleaned.contains("zoom.us/j/")
            || cleaned.contains("teams.microsoft.com/l/meetup-join")
        {
            return Some(cleaned.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ics_vevents_attendees_and_meet_urls() {
        let now = Utc::now();
        let start_str = (now + Duration::minutes(20)).format("%Y%m%dT%H%M%SZ");
        let end_str = (now + Duration::minutes(50)).format("%Y%m%dT%H%M%SZ");
        let sample = format!(
            "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:evt-123\r\nSUMMARY:M5 Pro Design Review\\, Part 1\\; Notes\\\\Team\r\nDTSTART:{start_str}\r\nDTEND:{end_str}\r\nLOCATION:https://meet.google.com/abc-defg-hij\r\nATTENDEE;CN=\"Anna Weber\":mailto:anna@nordlicht.io\r\nEND:VEVENT\r\nEND:VCALENDAR"
        );
        let events = parse_ics_events(&sample, now);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].title, "M5 Pro Design Review, Part 1; Notes\\Team");
        assert_eq!(
            events[0].conference_url.as_deref(),
            Some("https://meet.google.com/abc-defg-hij")
        );
        assert_eq!(events[0].attendees[0].name, "Anna Weber");
        assert_eq!(
            events[0].location.as_deref(),
            Some("https://meet.google.com/abc-defg-hij")
        );
    }

    #[test]
    fn parses_ics_multiline_description_and_location() {
        let now = Utc::now();
        let start_str = (now + Duration::minutes(30)).format("%Y%m%dT%H%M%SZ");
        let end_str = (now + Duration::minutes(60)).format("%Y%m%dT%H%M%SZ");
        let sample = format!(
            "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:evt-desc-1\r\nSUMMARY:Roadmap Sync\r\nDTSTART:{start_str}\r\nDTEND:{end_str}\r\nLOCATION:Raum 3B\\, Berlin\r\nDESCRIPTION:Agenda:\\n1. Q1 Ziele\\n2. Risiken\\\\Blocker\r\nEND:VEVENT\r\nEND:VCALENDAR"
        );
        let events = parse_ics_events(&sample, now);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].location.as_deref(), Some("Raum 3B, Berlin"));
        assert_eq!(
            events[0].description.as_deref(),
            Some("Agenda:\n1. Q1 Ziele\n2. Risiken\\Blocker")
        );
    }

    #[test]
    fn validate_ics_url_blocks_ssrf_targets_and_allows_https_or_webcal() {
        assert!(validate_ics_url("http://calendar.google.com/cal.ics").is_err());
        assert!(validate_ics_url("file:///etc/passwd").is_err());
        assert!(validate_ics_url("https://127.0.0.1/cal.ics").is_err());
        assert!(validate_ics_url("https://169.254.169.254/latest/meta-data").is_err());
        assert!(validate_ics_url("https://10.0.0.5/cal.ics").is_err());
        assert!(validate_ics_url("https://100.64.0.1/cal.ics").is_err());
        assert!(validate_ics_url("https://localhost/cal.ics").is_err());
        assert!(validate_ics_url("https://calendar.internal/cal.ics").is_err());
        assert!(validate_ics_url("https://[::1]/cal.ics").is_err());

        let webcal =
            validate_ics_url("webcal://calendar.google.com/calendar/ical/test/basic.ics").unwrap();
        assert_eq!(webcal.scheme(), "https");
        assert!(
            validate_ics_url("https://calendar.google.com/calendar/ical/test/basic.ics").is_ok()
        );
    }

    #[test]
    fn parse_ics_datetime_does_not_panic_on_multibyte_utf8_garbage() {
        assert!(parse_ics_datetime("übung-äßö-20260501T120000Z").is_none());
        assert!(parse_ics_datetime("🚀🔥✨🎉🗓️📅⏰").is_none());
    }
}
