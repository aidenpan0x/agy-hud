use crate::config::{CostRate, DisplayConfig, WeeklyCostPeriod, normalize_model_id};
use crate::probes::run_command_with_timeout;
use crate::sanitize::{sanitize_display_text, truncate_graphemes};
use crate::stdin::is_routed_cloud_model;
use crate::types::{AuthInfo, CostTotals, ScopedUsageWindow, StdinData, TranscriptData, UsageData};
use chrono::{Datelike, Local, TimeZone, Utc, Weekday};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;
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

/// Pick the configured rate for a transcript model name. An exact model match wins;
/// otherwise a rate also covers its model's reasoning-effort variants.
fn find_cost_rate<'a>(rates: &'a [CostRate], model: &str) -> Option<&'a CostRate> {
    let id = normalize_model_id(model);
    let covers_effort_variant = |rate: &&CostRate| {
        id.strip_prefix(normalize_model_id(&rate.model).as_str())
            .is_some_and(|rest| {
                matches!(rest, "-minimal" | "-low" | "-medium" | "-high" | "-xhigh")
            })
    };
    rates
        .iter()
        .find(|rate| normalize_model_id(&rate.model) == id)
        .or_else(|| rates.iter().find(covers_effort_variant))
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
            let rate = find_cost_rate(&d.cost_rates, model)?;
            usd += (usage.input_tokens as f64 * rate.input
                + usage.cache_read_tokens as f64 * rate.cache_read
                + usage.output_tokens as f64 * rate.output
                + usage.cache_creation_tokens as f64 * rate.cache_creation)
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
        let gcp_label = home_dir.and_then(read_agy_gcp_label);
        return Some(AuthInfo {
            user_label: gcp_label,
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
        let email_part = if display.auth_user_full_email {
            info.email.as_deref()
        } else {
            info.email.as_deref().and_then(|e| e.split('@').next())
        };

        if let Some(e) = email_part.filter(|s| !s.is_empty()) {
            let formatted_email = if display.auth_user_length == 0 {
                e.to_owned()
            } else {
                truncate_graphemes(e, display.auth_user_length, "…")
            };
            parts.push(formatted_email);

            if let Some(gcp) = info.user_label.as_deref().filter(|u| {
                u.starts_with("Org:") || u.starts_with("Project:") || u.starts_with("gcp:")
            }) {
                let formatted_gcp = if display.auth_user_length == 0 {
                    gcp.to_owned()
                } else {
                    truncate_graphemes(gcp, display.auth_user_length.max(80), "…")
                };
                parts.push(formatted_gcp);
            }
        } else if let Some(u) = info.user_label.as_deref().filter(|s| !s.is_empty()) {
            let formatted = if display.auth_user_length == 0 {
                u.to_owned()
            } else if u.starts_with("Org:") || u.starts_with("Project:") || u.starts_with("gcp:") {
                truncate_graphemes(u, display.auth_user_length.max(80), "…")
            } else {
                truncate_graphemes(u, display.auth_user_length, "…")
            };
            parts.push(formatted);
        }
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

const GCP_CACHE_TTL_MS: i64 = 24 * 60 * 60 * 1000;
const GCP_CACHE_RETRY_MS: i64 = 30 * 1000;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct GcpProjectsCacheFile {
    #[serde(default)]
    projects: BTreeMap<String, GcpCachedProject>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct GcpCachedProject {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    org_name: Option<String>,
    #[serde(default)]
    updated_at_ms: i64,
}

#[derive(Debug, Default)]
struct AgyStoredTokenMeta {
    project_id: Option<String>,
    region: Option<String>,
    org_name: Option<String>,
    access_token: Option<String>,
    refresh_token: Option<String>,
    client_id: Option<String>,
    client_secret: Option<String>,
}

impl AgyStoredTokenMeta {
    fn merge_missing(&mut self, other: Self) {
        if self.project_id.is_none() {
            self.project_id = other.project_id;
        }
        if self.region.is_none() {
            self.region = other.region;
        }
        if self.org_name.is_none() {
            self.org_name = other.org_name;
        }
        if self.access_token.is_none() {
            self.access_token = other.access_token;
        }
        if self.refresh_token.is_none() {
            self.refresh_token = other.refresh_token;
        }
        if self.client_id.is_none() {
            self.client_id = other.client_id;
        }
        if self.client_secret.is_none() {
            self.client_secret = other.client_secret;
        }
    }
}

fn clean_nonempty(raw: Option<&str>) -> Option<String> {
    raw.map(sanitize_display_text)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

fn read_agy_gcp_label(home_dir: &Path) -> Option<String> {
    let cli_dir = home_dir.join(".gemini").join("antigravity-cli");
    let settings_path = cli_dir.join("settings.json");

    let mut project: Option<String> = None;
    let mut loc: Option<String> = None;
    let mut display_name: Option<String> = None;
    let mut org_name: Option<String> = None;

    if let Ok(raw) = fs::read_to_string(&settings_path)
        && let Ok(val) = serde_json::from_str::<Value>(&raw)
        && let Some(gcp) = val.get("gcp").and_then(Value::as_object)
    {
        project = clean_nonempty(gcp.get("project").and_then(Value::as_str));
        loc = clean_nonempty(gcp.get("location").and_then(Value::as_str));
        display_name = clean_nonempty(
            gcp.get("projectName")
                .or_else(|| gcp.get("displayName"))
                .and_then(Value::as_str),
        );
        org_name = clean_nonempty(
            gcp.get("organization")
                .or_else(|| gcp.get("org"))
                .and_then(Value::as_str),
        );
    }

    let file_token_meta = read_agy_file_token_meta(&cli_dir, home_dir);
    if project.is_none() {
        project = file_token_meta.project_id.clone();
    }
    if loc.is_none() {
        loc = file_token_meta.region.clone();
    }
    if org_name.is_none() {
        org_name = file_token_meta.org_name.clone();
    }

    if project.is_none() || loc.is_none() {
        let (log_proj, log_loc) = read_agy_cli_log_gcp(&cli_dir.join("cli.log"));
        if project.is_none() {
            project = log_proj;
        }
        if loc.is_none() {
            loc = log_loc;
        }
    }

    let project_id = project?;
    let cache_path = cli_dir.join("agy-hud-data").join("gcp-projects-cache.json");
    let now_ms = Utc::now().timestamp_millis();

    let mut cache_file = fs::read_to_string(&cache_path)
        .ok()
        .and_then(|s| serde_json::from_str::<GcpProjectsCacheFile>(&s).ok())
        .unwrap_or_default();

    let mut needs_live_fetch = true;
    if let Some(cached) = cache_file.projects.get(&project_id) {
        if display_name.is_none() {
            display_name = clean_nonempty(cached.display_name.as_deref()).filter(|d| {
                !(project_id.starts_with("open-ai-") && d.eq_ignore_ascii_case(&project_id))
            });
        }
        if org_name.is_none() {
            org_name = clean_nonempty(cached.org_name.as_deref());
        }
        let age_ms = now_ms.saturating_sub(cached.updated_at_ms);
        let ttl = if display_name.is_some() && org_name.is_some() {
            GCP_CACHE_TTL_MS
        } else {
            GCP_CACHE_RETRY_MS
        };
        if age_ms >= 0 && age_ms < ttl {
            needs_live_fetch = false;
        }
    }

    if (display_name.is_none() || org_name.is_none())
        && needs_live_fetch
        && is_real_user_home(home_dir)
    {
        let mut meta = file_token_meta;
        if let Some(kc_meta) = read_macos_keychain_token_meta() {
            meta.merge_missing(kc_meta);
        }
        if org_name.is_none() {
            org_name = meta.org_name;
        }
        if let Some(token) = meta.access_token.as_deref() {
            let (mut fetched_name, mut fetched_org) = fetch_crm_project_and_org(&project_id, token);
            if fetched_name.is_none()
                && fetched_org.is_none()
                && let Some(rt) = meta.refresh_token.as_deref()
                && let Some(fresh_token) = refresh_google_access_token(
                    rt,
                    meta.client_id.as_deref(),
                    meta.client_secret.as_deref(),
                )
            {
                (fetched_name, fetched_org) = fetch_crm_project_and_org(&project_id, &fresh_token);
            }
            if display_name.is_none() {
                display_name = fetched_name;
            }
            if org_name.is_none() {
                org_name = fetched_org;
            }
        } else if let Some(rt) = meta.refresh_token.as_deref()
            && let Some(fresh_token) = refresh_google_access_token(
                rt,
                meta.client_id.as_deref(),
                meta.client_secret.as_deref(),
            )
        {
            let (fetched_name, fetched_org) = fetch_crm_project_and_org(&project_id, &fresh_token);
            if display_name.is_none() {
                display_name = fetched_name;
            }
            if org_name.is_none() {
                org_name = fetched_org;
            }
        }
        cache_file.projects.insert(
            project_id.clone(),
            GcpCachedProject {
                display_name: display_name.clone(),
                org_name: org_name.clone(),
                updated_at_ms: now_ms,
            },
        );
        if let Some(parent) = cache_path.parent()
            && fs::create_dir_all(parent).is_ok()
            && let Ok(serialized) = serde_json::to_string_pretty(&cache_file)
        {
            let _ = fs::write(&cache_path, serialized);
        }
    }

    let proj_display = display_name.unwrap_or(project_id);
    let proj_label = match loc {
        Some(l) => format!("Project:{proj_display} ({l})"),
        None => format!("Project:{proj_display}"),
    };

    match org_name {
        Some(org) => Some(format!("Org:{org} · {proj_label}")),
        None => Some(proj_label),
    }
}

fn is_real_user_home(home_dir: &Path) -> bool {
    std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .ok()
        .is_some_and(|h| Path::new(h.trim()) == home_dir)
}

fn decode_base64_std(input: &str) -> Option<String> {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut lut = [255u8; 256];
    for (idx, &b) in TABLE.iter().enumerate() {
        lut[b as usize] = idx as u8;
    }
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0u8;
    for b in input.bytes() {
        if b == b'=' || b.is_ascii_whitespace() {
            continue;
        }
        let val = lut[b as usize];
        if val == 255 {
            return None;
        }
        buf = (buf << 6) | u32::from(val);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    String::from_utf8(out).ok()
}

fn parse_stored_token_json(raw: &str) -> Option<AgyStoredTokenMeta> {
    let trimmed = raw.trim();
    let decoded_storage: Option<String> = trimmed
        .strip_prefix("go-keyring-base64:")
        .and_then(decode_base64_std);
    let json_str = decoded_storage.as_deref().unwrap_or(trimmed);
    let val = serde_json::from_str::<Value>(json_str.trim()).ok()?;
    let project_id = clean_nonempty(
        val.get("project_id")
            .or_else(|| val.get("quota_project_id"))
            .or_else(|| val.get("projectId"))
            .and_then(Value::as_str),
    );
    let region = clean_nonempty(
        val.get("region")
            .or_else(|| val.get("location"))
            .and_then(Value::as_str),
    );
    let org_name = clean_nonempty(
        val.get("organization_name")
            .or_else(|| val.get("organizationName"))
            .and_then(Value::as_str),
    );
    let access_token = val
        .get("token")
        .and_then(|t| t.get("access_token"))
        .or_else(|| val.get("access_token"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let refresh_token = val
        .get("token")
        .and_then(|t| t.get("refresh_token"))
        .or_else(|| val.get("refresh_token"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let client_id = val
        .get("token")
        .and_then(|t| t.get("client_id"))
        .or_else(|| val.get("client_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let client_secret = val
        .get("token")
        .and_then(|t| t.get("client_secret"))
        .or_else(|| val.get("client_secret"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    Some(AgyStoredTokenMeta {
        project_id,
        region,
        org_name,
        access_token,
        refresh_token,
        client_id,
        client_secret,
    })
}

fn read_agy_file_token_meta(cli_dir: &Path, home_dir: &Path) -> AgyStoredTokenMeta {
    let candidates = [
        cli_dir.join("antigravity-oauth-token-unified"),
        cli_dir.join("antigravity-oauth-token"),
        home_dir
            .join(".gemini")
            .join("jetski-standalone-oauth-token"),
    ];
    let mut merged = AgyStoredTokenMeta::default();
    for path in candidates {
        if let Ok(raw) = fs::read_to_string(path)
            && let Some(meta) = parse_stored_token_json(&raw)
        {
            merged.merge_missing(meta);
        }
    }
    merged
}

fn read_macos_keychain_token_meta() -> Option<AgyStoredTokenMeta> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let lookups = [
        ("gemini", "antigravity-unified"),
        ("gemini", "business"),
        ("gemini", "consumer"),
        ("antigravity-oauth-token-unified", "gemini"),
        ("antigravity-oauth-token", "gemini"),
        ("antigravity-oauth-token-unified-session", "gemini"),
        ("antigravity-oauth-token", "antigravity-unified"),
        ("antigravity-oauth-token-unified", "antigravity-unified"),
    ];
    let mut merged = AgyStoredTokenMeta::default();
    let mut found_any = false;
    for (service, account) in lookups {
        let mut cmd = Command::new("/usr/bin/security");
        cmd.args(["find-generic-password", "-s", service, "-a", account, "-w"]);
        if let Some(out) = run_command_with_timeout(&mut cmd, Duration::from_millis(800))
            && out.status.success()
            && let Ok(raw) = String::from_utf8(out.stdout)
            && let Some(meta) = parse_stored_token_json(&raw)
        {
            found_any = true;
            merged.merge_missing(meta);
            if merged.access_token.is_some() && merged.org_name.is_some() {
                break;
            }
        }
    }
    found_any.then_some(merged)
}

fn read_agy_cli_log_gcp(log_path: &Path) -> (Option<String>, Option<String>) {
    let Ok(raw) = fs::read_to_string(log_path) else {
        return (None, None);
    };
    let mut project = None;
    let mut loc = None;
    for line in raw.lines().rev() {
        if project.is_none()
            && let Some(idx) = line.find("quotaProject=")
        {
            let rest = &line[idx + "quotaProject=".len()..];
            let token = rest
                .split(|c: char| c.is_whitespace() || c == ',' || c == ';')
                .next();
            project = clean_nonempty(token);
        }
        if loc.is_none()
            && let Some(p_idx) = line.find("/projects/")
        {
            let after_proj = &line[p_idx + "/projects/".len()..];
            if let Some(l_idx) = after_proj.find("/locations/") {
                let after_loc = &after_proj[l_idx + "/locations/".len()..];
                let loc_tok = after_loc
                    .split(|c: char| c == ':' || c == '/' || c == '?' || c.is_whitespace())
                    .next();
                loc = clean_nonempty(loc_tok);
            }
        }
        if project.is_some() && loc.is_some() {
            break;
        }
    }
    (project, loc)
}

pub fn parse_crm_project_response(
    raw: &str,
    target_project_id: &str,
) -> (Option<String>, Option<String>) {
    let Ok(val) = serde_json::from_str::<Value>(raw) else {
        return (None, None);
    };
    if val.get("error").is_some() {
        return (None, None);
    }
    if let Some(projects) = val.get("projects").and_then(Value::as_array) {
        let is_active = |p: &&Value| -> bool {
            p.get("state")
                .or_else(|| p.get("lifecycleState"))
                .and_then(Value::as_str)
                .is_none_or(|s| s.eq_ignore_ascii_case("ACTIVE"))
        };
        let is_shadow = target_project_id.starts_with("open-ai-");
        let exact = projects.iter().filter(is_active).find(|p| {
            p.get("projectId")
                .and_then(Value::as_str)
                .is_some_and(|id| id.eq_ignore_ascii_case(target_project_id))
        });
        let shadow_user_proj = is_shadow
            .then(|| {
                let non_shadow: Vec<&Value> = projects
                    .iter()
                    .filter(is_active)
                    .filter(|p| {
                        p.get("projectId")
                            .and_then(Value::as_str)
                            .is_none_or(|id| !id.starts_with("open-ai-"))
                    })
                    .collect();
                non_shadow
                    .iter()
                    .copied()
                    .find(|p| {
                        let id = p.get("projectId").and_then(Value::as_str).unwrap_or("");
                        let disp = p
                            .get("displayName")
                            .or_else(|| p.get("name"))
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        let has_agy = id.to_ascii_lowercase().contains("antigravity")
                            || disp.to_ascii_lowercase().contains("antigravity");
                        let is_env_suffix = id.ends_with("-staging")
                            || id.ends_with("-dev")
                            || id.ends_with("-test");
                        has_agy && !is_env_suffix
                    })
                    .or_else(|| {
                        non_shadow.iter().copied().find(|p| {
                            let id = p.get("projectId").and_then(Value::as_str).unwrap_or("");
                            let disp = p
                                .get("displayName")
                                .or_else(|| p.get("name"))
                                .and_then(Value::as_str)
                                .unwrap_or("");
                            id.to_ascii_lowercase().contains("antigravity")
                                || disp.to_ascii_lowercase().contains("antigravity")
                        })
                    })
                    .or_else(|| non_shadow.first().copied())
            })
            .flatten();
        let matched = if is_shadow {
            shadow_user_proj.or(exact)
        } else {
            exact
        };
        let Some(proj) = matched else {
            return (None, None);
        };
        let display =
            clean_nonempty(proj.get("displayName").and_then(Value::as_str)).or_else(|| {
                proj.get("name")
                    .and_then(Value::as_str)
                    .filter(|n| !n.starts_with("projects/"))
                    .and_then(|n| clean_nonempty(Some(n)))
            });
        let parent = extract_crm_parent(proj.get("parent"));
        return (display, parent);
    }
    if let Some(id) = val.get("projectId").and_then(Value::as_str)
        && !id.eq_ignore_ascii_case(target_project_id)
    {
        return (None, None);
    }
    let display = clean_nonempty(val.get("displayName").and_then(Value::as_str)).or_else(|| {
        val.get("name")
            .and_then(Value::as_str)
            .filter(|n| !n.starts_with("projects/"))
            .and_then(|n| clean_nonempty(Some(n)))
    });
    let parent = extract_crm_parent(val.get("parent"));
    (display, parent)
}

fn extract_crm_parent(parent_val: Option<&Value>) -> Option<String> {
    let v = parent_val?;
    if let Some(s) = v.as_str() {
        return clean_nonempty(Some(s));
    }
    let obj = v.as_object()?;
    let ptype = clean_nonempty(obj.get("type").and_then(Value::as_str))?;
    let pid = clean_nonempty(obj.get("id").and_then(Value::as_str))?;
    match ptype.as_str() {
        "organization" | "organizations" => Some(format!("organizations/{pid}")),
        "folder" | "folders" => Some(format!("folders/{pid}")),
        _ => None,
    }
}

pub fn parse_crm_org_response(raw: &str) -> Option<String> {
    let val = serde_json::from_str::<Value>(raw).ok()?;
    if let Some(orgs) = val.get("organizations").and_then(Value::as_array)
        && let Some(first) = orgs.first()
    {
        return clean_nonempty(first.get("displayName").and_then(Value::as_str));
    }
    clean_nonempty(val.get("displayName").and_then(Value::as_str))
}

fn refresh_google_access_token(
    refresh_token: &str,
    client_id: Option<&str>,
    client_secret: Option<&str>,
) -> Option<String> {
    let cid = client_id
        .map(str::to_owned)
        .or_else(|| std::env::var("AGY_OAUTH_CLIENT_ID").ok())?;
    let csec = client_secret
        .map(str::to_owned)
        .or_else(|| std::env::var("AGY_OAUTH_CLIENT_SECRET").ok())?;
    let form_rt = format!("refresh_token={refresh_token}");
    let form_client_id = format!("client_id={cid}");
    let form_secret = format!("client_secret={csec}");
    let mut cmd = Command::new("curl");
    cmd.args([
        "-sS",
        "--max-time",
        "1.5",
        "-X",
        "POST",
        "https://oauth2.googleapis.com/token",
        "--data-urlencode",
        &form_client_id,
        "--data-urlencode",
        &form_secret,
        "--data-urlencode",
        &form_rt,
        "--data-urlencode",
        "grant_type=refresh_token",
    ]);
    let out = run_command_with_timeout(&mut cmd, Duration::from_millis(1600))?;
    if !out.status.success() {
        return None;
    }
    let body = String::from_utf8(out.stdout).ok()?;
    let val = serde_json::from_str::<Value>(&body).ok()?;
    val.get("access_token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn curl_crm_get(url: &str, access_token: &str) -> Option<String> {
    let auth_header = format!("Authorization: Bearer {access_token}");
    let mut cmd = Command::new("curl");
    cmd.args(["-sS", "--max-time", "1.5", "-H", &auth_header, url]);
    let out = run_command_with_timeout(&mut cmd, Duration::from_millis(1600))?;
    if !out.status.success() {
        return None;
    }
    let body = String::from_utf8(out.stdout).ok()?;
    let val = serde_json::from_str::<Value>(&body).ok()?;
    if val.get("error").is_some() {
        return None;
    }
    Some(body)
}

fn fetch_crm_project_and_org(
    project_id: &str,
    access_token: &str,
) -> (Option<String>, Option<String>) {
    let search_url = "https://cloudresourcemanager.googleapis.com/v3/projects:search?pageSize=100";
    let (mut display_name, mut parent) = curl_crm_get(search_url, access_token)
        .map(|body| parse_crm_project_response(&body, project_id))
        .unwrap_or((None, None));

    if display_name.is_none() && !project_id.starts_with("open-ai-") {
        let direct_url =
            format!("https://cloudresourcemanager.googleapis.com/v1/projects/{project_id}");
        if let Some(body) = curl_crm_get(&direct_url, access_token) {
            let (d, p) = parse_crm_project_response(&body, project_id);
            display_name = d;
            if parent.is_none() {
                parent = p;
            }
        }
    }

    let mut org_name = None;
    let mut current_parent = parent;
    for _ in 0..4 {
        let Some(p) = current_parent.as_deref() else {
            break;
        };
        if p.starts_with("organizations/") {
            let org_url = format!("https://cloudresourcemanager.googleapis.com/v3/{p}");
            if let Some(body) = curl_crm_get(&org_url, access_token) {
                org_name = parse_crm_org_response(&body);
            }
            break;
        } else if p.starts_with("folders/") {
            let folder_url = format!("https://cloudresourcemanager.googleapis.com/v3/{p}");
            if let Some(body) = curl_crm_get(&folder_url, access_token)
                && let Ok(val) = serde_json::from_str::<Value>(&body)
            {
                current_parent = clean_nonempty(val.get("parent").and_then(Value::as_str));
            } else {
                break;
            }
        } else {
            break;
        }
    }

    if org_name.is_none() {
        let org_search_url = "https://cloudresourcemanager.googleapis.com/v3/organizations:search";
        if let Some(body) = curl_crm_get(org_search_url, access_token) {
            org_name = parse_crm_org_response(&body);
        }
    }

    (display_name, org_name)
}
