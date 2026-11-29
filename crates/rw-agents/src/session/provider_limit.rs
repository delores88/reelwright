use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::{Date, Month, OffsetDateTime, UtcOffset, format_description::well_known::Rfc3339};

/// The only provider diagnostic fields that may be saved or sent to the desktop.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LimitFields {
    event: String,
    code: String,
    pub resets_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset_hint: Option<String>,
}

impl LimitFields {
    pub(crate) fn receipt(&self, provider: &str, ok: bool) -> Value {
        let mut receipt = json!(self);
        receipt["ok"] = json!(ok);
        receipt["provider"] = json!(provider);
        receipt["status"] = json!("provider_limit");
        receipt
    }
}

#[derive(Debug)]
pub struct ProviderLimit {
    pub provider: &'static str,
    pub fields: LimitFields,
}

impl std::fmt::Display for ProviderLimit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} usage limit reached", self.provider)
    }
}

impl std::error::Error for ProviderLimit {}

impl ProviderLimit {
    pub(super) fn fallback(mut self, previous: Option<Self>) -> Self {
        if let Some(other) = previous {
            self.fields.resets_at = self.fields.resets_at.or(other.fields.resets_at);
            self.fields.reset_hint = self
                .fields
                .reset_hint
                .or(other.fields.reset_hint)
                .filter(|_| self.fields.resets_at.is_none());
        }
        self
    }
    pub fn receipt(&self, ok: bool) -> Value {
        self.fields.receipt(self.provider, ok)
    }

    pub(super) fn error(provider: &'static str, error: &Value) -> Option<Self> {
        let mut report = Evidence::default();
        report.read(error, 0);
        report.limit(provider)
    }

    pub(super) fn claude(event: &Value) -> Option<Self> {
        let info = &event["rate_limit_info"];
        // A plan window can read "rejected" while the account's extra usage carries the turn:
        // Claude Code then answers normally on overage, so that notice is not a stop.
        let overage_carries = info["rateLimitType"] != "overage"
            && (info["isUsingOverage"] == true
                || matches!(info["overageStatus"].as_str(), Some("allowed" | "allowed_warning")));
        if event["type"] == "rate_limit_event"
            && info["status"] == "rejected"
            && !overage_carries
            && info["rateLimitType"].as_str().is_none_or(|bucket| {
                matches!(
                    bucket,
                    "five_hour" | "seven_day" | "seven_day_opus" | "seven_day_sonnet" | "overage"
                )
            })
        {
            let mut report = Evidence {
                limited: true,
                ..Default::default()
            };
            report.read(info, 0);
            return report.limit("claude");
        }
        if event["type"] == "assistant" && event["error"] == "rate_limit" {
            let mut report = Evidence::default();
            for block in event["message"]["content"].as_array().into_iter().flatten() {
                if block["type"] == "text" {
                    report.read(&block["text"], 0);
                }
            }
            return report.limit("claude");
        }
        if event["type"] == "result"
            && (event["is_error"] == true || event["subtype"] != "success")
            && !matches!(
                event["subtype"].as_str(),
                Some("error_max_turns" | "error_max_budget_usd")
            )
        {
            return Self::error("claude", event);
        }
        None
    }
}

#[derive(Default)]
struct Evidence {
    limited: bool,
    resets_at: Option<String>,
    hint: Option<String>,
}

impl Evidence {
    fn limit(self, provider: &'static str) -> Option<ProviderLimit> {
        self.limited.then(|| ProviderLimit {
            provider,
            fields: LimitFields {
                event: "provider_limit".into(),
                code: "usage_limit_exceeded".into(),
                reset_hint: self.hint.filter(|_| self.resets_at.is_none()),
                resets_at: self.resets_at,
            },
        })
    }

    fn read(&mut self, value: &Value, depth: usize) {
        if depth > 6 {
            return;
        }
        match value {
            Value::Object(fields) => {
                for (key, v) in fields {
                    match key.as_str() {
                        "resets_at" | "resetsAt" | "reset_at" | "resetAt" => {
                            if let Some(date) = reset_time(v) {
                                self.resets_at = Some(date);
                            }
                        }
                        "usageLimitExceeded" => {
                            self.limited = true;
                            self.read(v, depth + 1);
                        }
                        "code"
                        | "type"
                        | "httpStatusCode"
                        | "status_code"
                        | "error"
                        | "errors"
                        | "data"
                        | "details"
                        | "additionalDetails"
                        | "codexErrorInfo"
                        | "message"
                        | "result"
                        | "reason"
                        | "httpConnectionFailed" => self.read(v, depth + 1),
                        _ => (),
                    }
                }
            }
            Value::Array(items) => {
                for item in items.iter().take(16) {
                    self.read(item, depth + 1);
                }
            }
            Value::String(message) => {
                let bounded: String = message.chars().take(8192).collect();
                let lower = bounded.to_ascii_lowercase();
                self.limited |= lower == "usagelimitexceeded"
                    || [
                        "usage_limit_reached",
                        "usage_limit_exceeded",
                        "usage limit reached",
                        "usage limit exceeded",
                        "usage limit has been reached",
                        "hit your usage limit",
                        "reached your usage limit",
                        "reached your api usage limit",
                        "hit your limit",
                        "out of extra usage",
                        "usage cap reached",
                        "credits_required",
                    ]
                    .iter()
                    .any(|s| lower.contains(s));
                // Some CLI versions embed the upstream JSON error body in an RPC message.
                if let Some(start) = bounded.find('{')
                    && let Some(Ok(nested)) = serde_json::Deserializer::from_str(&bounded[start..])
                        .into_iter::<Value>()
                        .next()
                {
                    self.read(&nested, depth + 1);
                }
                for marker in [
                    "resets at ",
                    "resets ",
                    "reset at ",
                    "try again at ",
                    "try again ",
                ] {
                    let Some((_, suffix)) = lower.split_once(marker) else {
                        continue;
                    };
                    if let Some(word) = suffix.split_ascii_whitespace().next() {
                        let token = word.trim_matches(['.', ',', ';', ')']);
                        if let Some(when) = reset_time(&json!(token.to_ascii_uppercase())) {
                            self.resets_at.get_or_insert(when);
                        }
                    }
                    if let Some(hint) = reset_hint(suffix) {
                        self.hint = Some(hint);
                    }
                    break;
                }
            }
            _ => (),
        }
    }
}

fn reset_time(v: &Value) -> Option<String> {
    let timestamp = if let Some(epoch) = v.as_i64() {
        OffsetDateTime::from_unix_timestamp(epoch).ok()?
    } else {
        let text = v.as_str()?;
        OffsetDateTime::parse(text, &Rfc3339).ok()?
    };
    timestamp
        .to_offset(UtcOffset::UTC)
        .replace_nanosecond(0)
        .ok()?
        .format(&Rfc3339)
        .ok()
}

// Render only calendar and clock components. A local clock has no UTC offset.
fn reset_hint(text: &str) -> Option<String> {
    let mut words = text.split_ascii_whitespace();
    let first = words.next()?;
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let full = [
        "january",
        "february",
        "march",
        "april",
        "may",
        "june",
        "july",
        "august",
        "september",
        "october",
        "november",
        "december",
    ];
    let name = first.trim_end_matches('.');
    if let Some(index) = months
        .iter()
        .position(|m| m.eq_ignore_ascii_case(name))
        .or_else(|| full.iter().position(|m| *m == name))
    {
        let word = words.next()?.trim_end_matches(',');
        let day_digits = word.trim_end_matches(|c: char| c.is_ascii_alphabetic());
        let day: u8 = day_digits.parse().ok()?;
        let ordinal = &word[day_digits.len()..];
        if !matches!(ordinal, "" | "st" | "nd" | "rd" | "th") {
            return None;
        }
        let mut clock = words.next()?;
        let year = clock.trim_end_matches(',');
        let year = if year.len() == 4 && year.bytes().all(|b| b.is_ascii_digit()) {
            let year: i32 = year.parse().ok()?;
            clock = words.next()?;
            Some(year)
        } else {
            None
        };
        Date::from_calendar_date(
            year.unwrap_or(2000),
            Month::try_from((index + 1) as u8).ok()?,
            day,
        )
        .ok()?;
        if clock == "at" {
            clock = words.next()?;
        }
        let local = clock_hint(clock, words.next())?;
        let mut hint = format!("{} {day}{ordinal}", months[index]);
        if let Some(year) = year {
            hint.push_str(&format!(", {year:04}"));
        }
        return Some(format!("{hint} {local}"));
    }
    clock_hint(first, words.next())
}

fn clock_hint(clock: &str, next: Option<&str>) -> Option<String> {
    let clock = clock.trim_end_matches([',', '.', ')']);
    let (clock, meridiem) = if let Some(clock) = clock.strip_suffix("am") {
        (clock, Some("AM"))
    } else if let Some(clock) = clock.strip_suffix("pm") {
        (clock, Some("PM"))
    } else {
        (
            clock,
            next.and_then(|w| match w.trim_end_matches([',', '.', ')']) {
                "am" => Some("AM"),
                "pm" => Some("PM"),
                _ => None,
            }),
        )
    };
    let (hour, minute) = clock
        .split_once(':')
        .map_or((clock, None), |(h, m)| (h, Some(m)));
    if hour.len() > 2 || !hour.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let h: u8 = hour.parse().ok()?;
    if meridiem.is_some() && !(1..=12).contains(&h) || h > 23 {
        return None;
    }
    let mut hint = h.to_string();
    if let Some(m) = minute {
        if m.len() != 2 || !m.bytes().all(|c| c.is_ascii_digit()) || m.parse::<u8>().ok()? >= 60 {
            return None;
        }
        hint.push(':');
        hint.push_str(m);
    } else if meridiem.is_none() {
        return None;
    }
    if let Some(period) = meridiem {
        hint.push(' ');
        hint.push_str(period);
    }
    Some(hint)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_quota_propagates_only_known_fields_and_utc() {
        let response = json!({"code":-32000,"message":"Request failed",
            "data":{"error":{"type":"usage_limit_reached","resets_at":1700000000,"details":"private fixture text"}}});
        let limit = ProviderLimit::error("codex", &response).unwrap();
        assert_eq!(
            limit.receipt(false),
            json!({"ok":false,"event":"provider_limit",
            "code":"usage_limit_exceeded","provider":"codex","status":"provider_limit",
            "resets_at":"2023-11-14T22:13:20Z"})
        );
        let rpc = json!({"codexErrorInfo":"usageLimitExceeded",
            "message":"HTTP 429: {\"error\":{\"resets_at\":\"2026-12-02T16:33:00.345-07:00\"}}, request omitted"});
        assert_eq!(
            ProviderLimit::error("codex", &rpc)
                .unwrap()
                .fields
                .resets_at
                .as_deref(),
            Some("2026-12-02T23:33:00Z")
        );
    }

    #[test]
    fn local_quota_hint_preserves_the_provider_day_without_guessing_an_offset() {
        let error = json!({"message":"You've hit your usage limit. … try again at Dec 2nd, 2026 4:33 PM. private fixture text"});
        let receipt = ProviderLimit::error("codex", &error).unwrap().receipt(true);
        assert_eq!(receipt["reset_hint"], "Dec 2nd, 2026 4:33 PM");
        assert_eq!(receipt["resets_at"], Value::Null);
        assert!(!receipt.to_string().contains("private fixture"));
        assert_eq!(reset_hint("7pm. untrusted text").as_deref(), Some("7 PM"));
        assert_eq!(reset_hint("feb 30th, 2026 4:33 pm"), None);
        assert_eq!(reset_hint("contact the administrator"), None);
    }

    #[test]
    fn claude_subscription_rejections_are_distinct_from_warnings_and_transient_throttles() {
        for status in ["allowed", "allowed_warning"] {
            let notice = json!({"type":"rate_limit_event","rate_limit_info":{"status":status,"resetsAt":1700000000}});
            assert!(ProviderLimit::claude(&notice).is_none());
        }
        let rejected = json!({"type":"rate_limit_event","rate_limit_info":{"status":"rejected",
            "rateLimitType":"five_hour","resetsAt":1700000000}});
        assert_eq!(
            ProviderLimit::claude(&rejected)
                .unwrap()
                .fields
                .resets_at
                .as_deref(),
            Some("2023-11-14T22:13:20Z")
        );
        for event in [
            json!({"type":"result","subtype":"success","is_error":false,"result":"The usage limit has been reached."}),
            json!({"type":"result","subtype":"error_max_turns","is_error":true,"result":"You've hit your limit"}),
            json!({"type":"result","subtype":"error_during_execution","is_error":true,"result":"429 rate_limit_error: requests per minute"}),
            json!({"type":"rate_limit_event","rate_limit_info":{"status":"rejected","rateLimitType":"requests_per_minute"}}),
            // Weekly window full, extra usage on: Claude Code keeps answering on overage.
            json!({"type":"rate_limit_event","rate_limit_info":{"status":"rejected","rateLimitType":"seven_day",
                "overageStatus":"allowed","isUsingOverage":true,"resetsAt":1796133600}}),
        ] {
            assert!(ProviderLimit::claude(&event).is_none());
        }
        // Extra usage refused or spent: a real stop.
        for info in [
            json!({"status":"rejected","rateLimitType":"seven_day","overageStatus":"rejected","isUsingOverage":false}),
            json!({"status":"rejected","rateLimitType":"overage","overageStatus":"allowed","isUsingOverage":true}),
        ] {
            assert!(ProviderLimit::claude(&json!({"type":"rate_limit_event","rate_limit_info":info})).is_some());
        }
        let limit =
            ProviderLimit::claude(&json!({"type":"result","subtype":"success","is_error":true,
            "result":"You've hit your limit · resets 6:30pm (America/Denver)"}))
            .unwrap();
        assert_eq!(limit.fields.reset_hint.as_deref(), Some("6:30 PM"));
        assert!(
            ProviderLimit::error(
                "codex",
                &json!({"code":429,"message":"Rate limit exceeded",
            "codexErrorInfo":{"httpConnectionFailed":{"httpStatusCode":429}}})
            )
            .is_none()
        );
    }
}
