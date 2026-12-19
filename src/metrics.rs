use crate::config::{DisplayConfig, WeeklyCostPeriod};
use crate::sanitize::{sanitize_display_text, truncate_graphemes};
use crate::stdin::is_routed_cloud_model;
use crate::types::{AuthInfo, CostTotals, ScopedUsageWindow, StdinData, TranscriptData, UsageData};
use chrono::{Datelike, Local, TimeZone, Weekday};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

pub const FIVE_HOUR_WINDOW_MS: i64 = 5 * 60 * 60 * 1000;
pub const SEVEN_DAY_WINDOW_MS: i64 = 7 * 24 * 60 * 60 * 1000;

const MIN_USED_PERCENT: f64 = 10.0;
const WARNING_PROJECTED_PERCENT: f64 = 90.0;
const CRITICAL_PROJECTED_PERCENT: f64 = 100.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsagePace {
    Normal,
    Warning,
    Critical,
}

impl UsagePace {
    pub fn is_alert(self) -> bool {
        matches!(self, Self::Warning | Self::Critical)
    }
}

#[derive(Debug, Clone)]
pub struct UsagePaces {
    pub five_hour: Option<UsagePace>,
    pub seven_day: Option<UsagePace>,
    pub scoped: Vec<Option<UsagePace>>,
    pub alert: bool,
    pub show_seven_day: bool,
}

/// Linearly project quota consumption against elapsed window time, matching `claude-hud/src/usage-pace.ts`.
pub fn get_usage_pace(
    percent: Option<u8>,
    reset_at_ms: Option<i64>,
    window_ms: i64,
    now_ms: i64,
) -> Option<UsagePace> {
    let pct = f64::from(percent?);
    let reset = reset_at_ms?;
    let remaining_ms = reset.saturating_sub(now_ms);
    if remaining_ms <= 0 || remaining_ms >= window_ms || window_ms <= 0 {
        return None;
    }
    if pct < MIN_USED_PERCENT {
        return Some(UsagePace::Normal);
    }
    let elapsed_fraction = (window_ms - remaining_ms) as f64 / window_ms as f64;
    if elapsed_fraction <= 0.0 {
        return None;
    }
    let projected = pct / elapsed_fraction;
    if projected > CRITICAL_PROJECTED_PERCENT {
        Some(UsagePace::Critical)
    } else if projected >= WARNING_PROJECTED_PERCENT {
        Some(UsagePace::Warning)
    } else {
        Some(UsagePace::Normal)
    }
}

pub fn resolve_usage_paces(
    usage: &UsageData,
    scoped_windows: &[ScopedUsageWindow],
    display: &DisplayConfig,
    now_ms: i64,
) -> UsagePaces {
    let enabled = display.usage_pace;
    let pace_of = |pct: Option<u8>, reset: Option<i64>, win_ms: i64| -> Option<UsagePace> {
        if enabled {
            get_usage_pace(pct, reset, win_ms, now_ms)
        } else {
            None
        }
    };

    let five_hour = pace_of(
        usage.five_hour,
        usage.five_hour_reset_at_ms,
        FIVE_HOUR_WINDOW_MS,
    );
    let seven_day = pace_of(
        usage.seven_day,
        usage.seven_day_reset_at_ms,
        SEVEN_DAY_WINDOW_MS,
    );
    let scoped: Vec<Option<UsagePace>> = scoped_windows
        .iter()
        .map(|w| pace_of(w.percent, w.reset_at_ms, SEVEN_DAY_WINDOW_MS))
        .collect();

    let alert = five_hour.is_some_and(UsagePace::is_alert)
        || seven_day.is_some_and(UsagePace::is_alert)
        || scoped.iter().any(|p| p.is_some_and(UsagePace::is_alert));

    let show_seven_day = usage.seven_day.is_some_and(|pct| {
        f64::from(pct) >= display.seven_day_threshold || seven_day.is_some_and(UsagePace::is_alert)
    });

    UsagePaces {
        five_hour,
        seven_day,
        scoped,
        alert,
        show_seven_day,
    }
}

// ---- Output speed tracker

const MIN_API_DELTA_MS: f64 = 250.0;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SpeedState {
    api_duration_ms: f64,
    usage_key: String,
    speed: Option<f64>,
}

/// Compute output speed (`tok/s`) from `cost.total_api_duration_ms` deltas, seamlessly
/// falling back to `transcript.derived_output_speed` when `agy` omits API duration.
pub fn resolve_output_speed(
    stdin: &StdinData,
    transcript: &TranscriptData,
    data_dir: &Path,
) -> Option<f64> {
    if let Some(speed) = track_api_duration_speed(stdin, data_dir) {
        return Some(speed);
    }
    transcript.derived_output_speed
}

fn track_api_duration_speed(stdin: &StdinData, data_dir: &Path) -> Option<f64> {
    let transcript_path = stdin.transcript_path.as_deref()?.trim();
    if transcript_path.is_empty() {
        return None;
    }
    let usage = stdin.context_window.as_ref()?.current_usage.as_ref()?;
    let output = usage.output_tokens?;
    let api_ms = stdin.cost.as_ref()?.total_api_duration_ms?;
    if !api_ms.is_finite() || api_ms < 0.0 {
        return None;
    }

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    transcript_path.hash(&mut hasher);
    let file = data_dir.join(format!("speed-{:016x}.json", hasher.finish()));
    let usage_key = format!(
        "{}:{}:{}:{}",
        usage.input_tokens.unwrap_or(0),
        output,
        usage.cache_creation_input_tokens.unwrap_or(0),
        usage.cache_read_input_tokens.unwrap_or(0)
    );

    let previous = fs::read_to_string(&file)
        .ok()
        .and_then(|s| serde_json::from_str::<SpeedState>(&s).ok());

    let Some(prev) = previous else {
        write_speed_state(
            &file,
            &SpeedState {
                api_duration_ms: api_ms,
                usage_key,
                speed: None,
            },
        );
        return None;
    };

    if api_ms < prev.api_duration_ms {
        write_speed_state(
            &file,
            &SpeedState {
                api_duration_ms: api_ms,
                usage_key,
                speed: None,
            },
        );
        return None;
    }

    if (api_ms - prev.api_duration_ms).abs() < f64::EPSILON {
        return prev.speed;
    }

    let delta_ms = api_ms - prev.api_duration_ms;
    let is_new_response = usage_key != prev.usage_key && output > 0;
    let speed = if is_new_response && delta_ms >= MIN_API_DELTA_MS {
        Some(output as f64 / (delta_ms / 1000.0))
    } else {
        prev.speed
    };

    write_speed_state(
        &file,
        &SpeedState {
            api_duration_ms: api_ms,
            usage_key,
            speed,
        },
    );
    speed
}

fn write_speed_state(path: &Path, state: &SpeedState) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string(state) {
        let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
        if fs::write(&tmp, json).is_ok() {
            let _ = fs::rename(&tmp, path);
        }
    }
}

// ---- Native session cost & cross-session daily/weekly ledger

pub fn get_native_cost_usd(stdin: &StdinData, allow_routed_cost: bool) -> Option<f64> {
    if !allow_routed_cost && is_routed_cloud_model(stdin) {
        return None;
    }
    let cost = stdin.cost.as_ref()?;
    let val = cost.total_cost_usd.or(cost.total_usd)?;
    (val.is_finite() && val >= 0.0).then_some(val)
}

#[derive(Default)]
pub(crate) struct SessionCost {
    pub usd: f64,
    pub estimated: bool,
    daily: BTreeMap<String, f64>,
}

impl SessionCost {
    fn before(&self, day: &str) -> f64 {
        // Undated records follow the ledger's first-observation rule.
        self.daily
            .iter()
            .filter(|(date, _)| !date.is_empty() && date.as_str() < day)
            .map(|(_, amount)| amount)
            .sum()
    }
}

// Global standard USD per million tokens, 2026-12-19.
// https://cloud.google.com/model-garden/pricing
fn gemini_rates(model: &str) -> Option<(f64, f64, f64, f64)> {
    let normalized = model
        .trim()
        .to_ascii_lowercase()
        .replace(" (", "-")
        .replace([' ', '_'], "-");
    let id = normalized.trim_end_matches(')').strip_prefix("gemini-4-")?;
    let (family, effort) = id.split_once('-').unwrap_or((id, ""));
    if !matches!(effort, "" | "minimal" | "low" | "medium" | "high" | "xhigh") {
        return None;
    }
    // Uncached input, cache reads, output, cache creation.
    match family {
        "carbon" | "argon" => Some((4.0, 0.20, 20.0, 4.0)),
        "neon" => Some((3.0, 0.15, 15.0, 3.75)),
        "hydrogen" => Some((1.5, 0.075, 7.5, 1.875)),
        _ => None,
    }
}

pub(crate) fn session_cost(
    stdin: &StdinData,
    transcript: &TranscriptData,
    d: &DisplayConfig,
) -> Option<SessionCost> {
    if let Some(usd) = get_native_cost_usd(stdin, d.show_routed_cost) {
        return Some(SessionCost {
            usd,
            ..Default::default()
        });
    }
    if !d.estimate_cost
        || stdin.cost.is_some()
        || transcript.agy_tokens_by_day.is_empty()
        || (!d.show_routed_cost && is_routed_cloud_model(stdin))
    {
        return None;
    }
    let mut daily = BTreeMap::new();
    for (date, models) in &transcript.agy_tokens_by_day {
        let mut usd = 0.0;
        for (model, usage) in models {
            // Refuse partial totals if a turn cannot be priced.
            let (input, cached, output, creation) = gemini_rates(model)?;
            usd += (usage.input_tokens as f64 * input
                + usage.cache_read_tokens as f64 * cached
                + usage.output_tokens as f64 * output
                + usage.cache_creation_tokens as f64 * creation)
                / 1_000_000.0;
        }
        daily.insert(date.clone(), usd);
    }
    Some(SessionCost {
        usd: daily.values().sum(),
        estimated: true,
        daily,
    })
}

pub fn format_usd(amount: f64) -> String {
    let safe = if amount.is_finite() && amount >= 0.0 {
        amount
    } else {
        0.0
    };
    if safe > 0.0 && safe < 0.01 {
        format!("${safe:.4}")
    } else if safe == 0.0 {
        "$0.00".to_owned()
    } else {
        format!("${safe:.2}")
    }
}

const SESSION_MAX_AGE_MS: i64 = 7 * 24 * 60 * 60 * 1000;
const LOCK_STALE_SECS: u64 = 5;
const LOCK_WAIT_MS: u64 = 150;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LedgerSession {
    #[serde(default)]
    estimated: bool,
    baseline: f64,
    #[serde(rename = "weekBaseline")]
    week_baseline: f64,
    total: f64,
    ts: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct WeekBucket {
    #[serde(default)]
    estimated: bool,
    start: i64,
    carry: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CostLedger {
    date: String,
    sessions: BTreeMap<String, LedgerSession>,
    week: WeekBucket,
}

/// Fold the active session's native cost into `cost-ledger.json` under an atomic lock file
/// and return today's and this week's cumulative spend.
pub fn get_cost_totals(
    stdin: &StdinData,
    allow_routed_cost: bool,
    seven_day_reset_at_ms: Option<i64>,
    weekly_period: WeeklyCostPeriod,
    data_dir: &Path,
    now_ms: i64,
) -> Option<CostTotals> {
    let cost = get_native_cost_usd(stdin, allow_routed_cost).map(|usd| SessionCost {
        usd,
        ..Default::default()
    });
    record_cost_totals(
        stdin,
        cost,
        seven_day_reset_at_ms,
        weekly_period,
        data_dir,
        now_ms,
    )
}

pub(crate) fn record_cost_totals(
    stdin: &StdinData,
    session: Option<SessionCost>,
    seven_day_reset_at_ms: Option<i64>,
    weekly_period: WeeklyCostPeriod,
    data_dir: &Path,
    now_ms: i64,
) -> Option<CostTotals> {
    let ledger_path = data_dir.join("cost-ledger.json");
    let has_session_id = non_empty_session_id(stdin).is_some();
    if !has_session_id && !ledger_path.exists() {
        let cost = session?;
        let window_start = match weekly_period_weekday(weekly_period) {
            Some(wd) => calendar_week_start_ms(now_ms, wd),
            None => seven_day_reset_at_ms.map(|r| r.saturating_sub(SEVEN_DAY_WINDOW_MS)),
        };
        return Some(CostTotals {
            today_usd: cost.usd - cost.before(&local_date_key(now_ms)),
            week_usd: window_start.map(|start| cost.usd - cost.before(&local_date_key(start))),
            today_estimated: cost.estimated,
            week_estimated: cost.estimated,
        });
    }
    with_file_lock(&ledger_path, || {
        update_cost_ledger(
            &ledger_path,
            stdin,
            session,
            seven_day_reset_at_ms,
            weekly_period,
            now_ms,
        )
    })
}

fn non_empty_session_id(stdin: &StdinData) -> Option<&str> {
    stdin
        .session_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            stdin
                .conversation_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
}

fn with_file_lock<T, F: FnOnce() -> T>(target: &Path, op: F) -> T {
    if let Some(parent) = target.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let lock_path = target.with_extension("json.lock");
    let deadline = Instant::now() + Duration::from_millis(LOCK_WAIT_MS);
    let mut held = false;

    while Instant::now() < deadline {
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock_path)
        {
            Ok(_) => {
                held = true;
                break;
            }
            Err(_) => {
                if let Ok(meta) = fs::metadata(&lock_path)
                    && let Some(elapsed) = meta.modified().ok().and_then(|m| m.elapsed().ok())
                    && elapsed > Duration::from_secs(LOCK_STALE_SECS)
                {
                    let _ = fs::remove_file(&lock_path);
                    continue;
                }
                thread::sleep(Duration::from_millis(5));
            }
        }
    }

    let result = op();
    if held {
        let _ = fs::remove_file(&lock_path);
    }
    result
}

fn update_cost_ledger(
    ledger_path: &Path,
    stdin: &StdinData,
    session: Option<SessionCost>,
    seven_day_reset_at_ms: Option<i64>,
    weekly_period: WeeklyCostPeriod,
    now_ms: i64,
) -> Option<CostTotals> {
    let today = local_date_key(now_ms);
    let stored = fs::read_to_string(ledger_path)
        .ok()
        .and_then(|s| serde_json::from_str::<CostLedger>(&s).ok());
    let mut changed = stored.is_none();
    let mut ledger = stored.unwrap_or_else(|| CostLedger {
        date: today.clone(),
        sessions: BTreeMap::new(),
        week: WeekBucket {
            estimated: false,
            start: now_ms,
            carry: 0.0,
        },
    });

    // Retain the weekly delta of evicted sessions.
    let mut expired_ids = Vec::new();
    for (id, s) in &ledger.sessions {
        if now_ms.saturating_sub(s.ts) > SESSION_MAX_AGE_MS {
            expired_ids.push(id.clone());
        }
    }
    for id in expired_ids {
        if let Some(s) = ledger.sessions.remove(&id) {
            ledger.week.carry += (s.total - s.week_baseline).max(0.0);
            ledger.week.estimated |= s.estimated && s.total > s.week_baseline;
            changed = true;
        }
    }

    if ledger.date != today {
        ledger.date = today;
        for s in ledger.sessions.values_mut() {
            s.baseline = s.total;
        }
        changed = true;
    }

    let window_start = match weekly_period_weekday(weekly_period) {
        Some(wd) => calendar_week_start_ms(now_ms, wd),
        None => seven_day_reset_at_ms.map(|r| r.saturating_sub(SEVEN_DAY_WINDOW_MS)),
    };

    if let Some(ws) = window_start
        && ledger.week.start < ws
    {
        for s in ledger.sessions.values_mut() {
            s.week_baseline = s.total;
        }
        ledger.week = WeekBucket {
            estimated: false,
            start: now_ms,
            carry: 0.0,
        };
        changed = true;
    }

    let session_id = non_empty_session_id(stdin).unwrap_or("");
    if !session_id.is_empty()
        && let Some(current) = session
    {
        let cost = current.usd;
        let estimated = current.estimated;
        let baseline = current.before(&ledger.date);
        let week_baseline = window_start
            .map(|start| current.before(&local_date_key(start)))
            .unwrap_or(0.0);
        if let Some(existing) = ledger.sessions.get_mut(session_id) {
            // A real bill replaces an estimate even when lower. Rescale prior
            // period baselines so a reconciliation does not count the session twice.
            if existing.estimated && !estimated {
                let scale = if existing.total > 0.0 {
                    cost / existing.total
                } else {
                    0.0
                };
                existing.baseline *= scale;
                existing.week_baseline *= scale;
                existing.total = cost;
                existing.estimated = false;
                changed = true;
            } else if existing.estimated == estimated && cost > existing.total {
                existing.baseline = existing.baseline.max(baseline);
                existing.week_baseline = existing.week_baseline.max(week_baseline);
                existing.total = cost;
                changed = true;
            }
            if now_ms.saturating_sub(existing.ts) >= 60_000 {
                existing.ts = now_ms;
                changed = true;
            } else {
                existing.ts = now_ms;
            }
        } else {
            ledger.sessions.insert(
                session_id.to_owned(),
                LedgerSession {
                    estimated,
                    baseline,
                    week_baseline,
                    total: cost,
                    ts: now_ms,
                },
            );
            changed = true;
        }
    }

    if ledger.sessions.is_empty() && ledger.week.carry == 0.0 {
        return None;
    }

    if changed && let Ok(serialized) = serde_json::to_string(&ledger) {
        let tmp = ledger_path.with_extension(format!("json.{}.tmp", std::process::id()));
        if fs::write(&tmp, serialized).is_ok() {
            let _ = fs::rename(&tmp, ledger_path);
        }
    }

    let today_usd: f64 = ledger
        .sessions
        .values()
        .map(|s| (s.total - s.baseline).max(0.0))
        .sum();
    let week_usd = window_start.map(|_| {
        let active_week: f64 = ledger
            .sessions
            .values()
            .map(|s| (s.total - s.week_baseline).max(0.0))
            .sum();
        ledger.week.carry + active_week
    });

    Some(CostTotals {
        today_usd,
        week_usd,
        today_estimated: ledger
            .sessions
            .values()
            .any(|s| s.estimated && s.total > s.baseline),
        week_estimated: ledger.week.estimated
            || ledger
                .sessions
                .values()
                .any(|s| s.estimated && s.total > s.week_baseline),
    })
}

pub(crate) fn local_date_key(now_ms: i64) -> String {
    if let Some(dt) = Local.timestamp_millis_opt(now_ms).single() {
        format!("{:04}-{:02}-{:02}", dt.year(), dt.month(), dt.day())
    } else {
        "1970-01-01".to_owned()
    }
}

fn weekly_period_weekday(period: WeeklyCostPeriod) -> Option<Weekday> {
    match period {
        WeeklyCostPeriod::Quota => None,
        WeeklyCostPeriod::Monday => Some(Weekday::Mon),
        WeeklyCostPeriod::Tuesday => Some(Weekday::Tue),
        WeeklyCostPeriod::Wednesday => Some(Weekday::Wed),
        WeeklyCostPeriod::Thursday => Some(Weekday::Thu),
        WeeklyCostPeriod::Friday => Some(Weekday::Fri),
        WeeklyCostPeriod::Saturday => Some(Weekday::Sat),
        WeeklyCostPeriod::Sunday => Some(Weekday::Sun),
    }
}

fn calendar_week_start_ms(now_ms: i64, start_day: Weekday) -> Option<i64> {
    let dt = Local.timestamp_millis_opt(now_ms).single()?;
    let cur_num = i64::from(dt.weekday().num_days_from_monday());
    let target_num = i64::from(start_day.num_days_from_monday());
    let days_back = (cur_num - target_num).rem_euclid(7);
    let target_date = dt.date_naive() - chrono::Days::new(days_back as u64);
    let naive_midnight = target_date.and_hms_opt(0, 0, 0)?;
    Local
        .from_local_datetime(&naive_midnight)
        .earliest()
        .map(|t| t.timestamp_millis())
}

// ---- Auth & Plan Tier resolution

pub fn resolve_auth_info(stdin: &StdinData, home_dir: Option<&Path>) -> Option<AuthInfo> {
    let email = stdin
        .email
        .as_deref()
        .map(sanitize_display_text)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    // API key environment override check
    let has_api_key = std::env::var("ANTHROPIC_API_KEY")
        .ok()
        .is_some_and(|v| !v.trim().is_empty())
        || std::env::var("GEMINI_API_KEY")
            .ok()
            .is_some_and(|v| !v.trim().is_empty() && stdin.plan_tier.is_none());

    if has_api_key && stdin.plan_tier.is_none() && email.is_none() {
        return Some(AuthInfo {
            plan_label: Some("API Key".to_owned()),
            user_label: None,
            email: None,
        });
    }

    // Antigravity native `plan_tier` (e.g. "Google AI Pro", "Gemini Enterprise Plus", "Team Standard")
    if let Some(tier) = stdin.plan_tier.as_deref() {
        let cleaned = sanitize_display_text(tier).trim().to_owned();
        if !cleaned.is_empty() {
            let gcp_label = home_dir.and_then(read_agy_gcp_label);
            return Some(AuthInfo {
                plan_label: Some(cleaned),
                user_label: gcp_label,
                email,
            });
        }
    }

    if email.is_some() {
        return Some(AuthInfo {
            email,
            ..Default::default()
        });
    }
    // Fallback to ~/.claude.json oauthAccount for compatibility
    let claude_json: PathBuf = home_dir?.join(".claude.json");
    let raw = fs::read_to_string(claude_json).ok()?;
    let val = serde_json::from_str::<Value>(&raw).ok()?;
    let acct = val.get("oauthAccount")?;
    let billing = acct
        .get("billingType")
        .or_else(|| acct.get("subscriptionType"))
        .and_then(Value::as_str)
        .map(|s| sanitize_display_text(s).trim().to_owned())
        .filter(|s| !s.is_empty());
    let email = acct
        .get("emailAddress")
        .and_then(Value::as_str)
        .map(|s| sanitize_display_text(s).trim().to_owned())
        .filter(|s| !s.is_empty());
    let display_name = acct
        .get("displayName")
        .and_then(Value::as_str)
        .map(|s| sanitize_display_text(s).trim().to_owned())
        .filter(|s| !s.is_empty());

    if billing.is_none() && email.is_none() && display_name.is_none() {
        return None;
    }

    Some(AuthInfo {
        plan_label: billing,
        user_label: display_name,
        email,
    })
}

pub fn format_auth_segment(auth: Option<&AuthInfo>, display: &DisplayConfig) -> Option<String> {
    let info = auth?;
    let mut parts = Vec::new();
    if display.show_auth
        && let Some(plan) = &info.plan_label
        && !plan.is_empty()
    {
        parts.push(plan.clone());
    }
    if display.show_auth_user {
        let raw_user = if display.auth_user_full_email {
            info.email.as_deref().or(info.user_label.as_deref())
        } else {
            info.email
                .as_deref()
                .and_then(|e| e.split('@').next())
                .or(info.user_label.as_deref())
        };
        if let Some(u) = raw_user
            && !u.is_empty()
        {
            let formatted = if display.auth_user_length == 0 {
                u.to_owned()
            } else if u.starts_with("gcp:") {
                truncate_graphemes(u, display.auth_user_length.max(40), "…")
            } else {
                truncate_graphemes(u, display.auth_user_length, "…")
            };
            parts.push(formatted);
        }
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn read_agy_gcp_label(home_dir: &Path) -> Option<String> {
    let settings_path = home_dir
        .join(".gemini")
        .join("antigravity-cli")
        .join("settings.json");
    let raw = fs::read_to_string(settings_path).ok()?;
    let val = serde_json::from_str::<Value>(&raw).ok()?;
    let gcp = val.get("gcp")?.as_object()?;
    let project = gcp
        .get("project")
        .and_then(Value::as_str)
        .map(|s| sanitize_display_text(s).trim().to_owned())
        .filter(|s| !s.is_empty())?;
    let loc = gcp
        .get("location")
        .and_then(Value::as_str)
        .map(|s| sanitize_display_text(s).trim().to_owned())
        .filter(|s| !s.is_empty());
    match loc {
        Some(l) => Some(format!("gcp:{project} ({l})")),
        None => Some(format!("gcp:{project}")),
    }
}
