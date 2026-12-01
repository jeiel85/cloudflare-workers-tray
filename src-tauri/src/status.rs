//! 가져온 원자료를 화면·트레이가 바로 쓰는 스냅숏으로 집계한다.
//! 네트워크·Tauri에 의존하지 않는 순수 로직이라 단위 테스트로 검증한다.

use std::collections::HashMap;

use chrono::{DateTime, Duration, DurationRound, Utc};
use serde::Serialize;

use crate::cloudflare::{Analytics, ApiError, CustomDomain, KvNamespace, ScriptInfo, ScriptMetrics};

/// 시간대별 추이의 버킷 수(1시간 단위).
pub const HOURS: usize = 24;
/// 일일 한도 대비 이 비율을 넘으면 경고.
const DAILY_WARN_RATIO: f64 = 0.8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Health {
    Ok,
    Warning,
    Error,
    Unconfigured,
}

#[derive(Debug, Clone, Serialize)]
pub struct Section<T> {
    pub data: Option<T>,
    pub error: Option<String>,
}

impl<T> Section<T> {
    pub fn from(result: Result<T, ApiError>, auth_hint: &str) -> Self {
        match result {
            Ok(data) => Self { data: Some(data), error: None },
            Err(e) if e.is_auth() => Self { data: None, error: Some(auth_hint.to_string()) },
            Err(e) => Self { data: None, error: Some(e.to_string()) },
        }
    }
    fn empty() -> Self {
        Self { data: None, error: None }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Failure {
    pub status: String,
    pub requests: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WorkerMetrics {
    pub requests: u64,
    pub errors: u64,
    pub error_rate_pct: f64,
    pub subrequests: u64,
    pub cpu_p50_ms: Option<f64>,
    pub cpu_p99_ms: Option<f64>,
    pub today_requests: u64,
    /// 오래된 시간부터 `HOURS`개.
    pub hourly_requests: Vec<u64>,
    pub hourly_errors: Vec<u64>,
    /// success를 뺀 실행 결과 상태, 많은 순.
    pub failures: Vec<Failure>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkerRow {
    pub name: String,
    pub created_on: Option<DateTime<Utc>>,
    pub modified_on: Option<DateTime<Utc>>,
    pub compatibility_date: Option<String>,
    pub usage_model: Option<String>,
    pub handlers: Vec<String>,
    pub has_assets: bool,
    pub last_deployed_from: Option<String>,
    pub domains: Vec<String>,
    /// 분석 조회가 실패하면 None.
    pub metrics: Option<WorkerMetrics>,
    pub health: Health,
}

#[derive(Debug, Clone, Serialize)]
pub struct Totals {
    pub requests: u64,
    pub errors: u64,
    pub error_rate_pct: f64,
    pub subrequests: u64,
    pub today_requests: u64,
    pub hourly_requests: Vec<u64>,
    pub hourly_errors: Vec<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Snapshot {
    pub health: Health,
    pub summary: String,
    pub workers: Vec<WorkerRow>,
    pub totals: Option<Totals>,
    /// 시간대별 배열의 첫 버킷 시작 시각(UTC 정시).
    pub hours_start: Option<DateTime<Utc>>,
    pub kv: Section<Vec<KvNamespace>>,
    pub workers_dev_subdomain: Section<String>,
    pub custom_domains_error: Option<String>,
    /// 전체 상태를 결정한 문제들. 비어 있지 않으면 화면 상단에 띄운다.
    pub problems: Vec<String>,
    pub fetched_at: Option<DateTime<Utc>>,
    pub refreshing: bool,
    pub threshold_pct: f64,
    pub daily_limit: u64,
    pub account_id: String,
}

pub struct Fetched {
    pub scripts: Result<Vec<ScriptInfo>, ApiError>,
    pub analytics: Result<Analytics, ApiError>,
    pub domains: Result<Vec<CustomDomain>, ApiError>,
    pub kv: Result<Vec<KvNamespace>, ApiError>,
    pub subdomain: Result<String, ApiError>,
}

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub error_rate_pct: f64,
    /// 0이면 일일 한도 비교를 하지 않는다.
    pub daily_limit: u64,
}

impl Snapshot {
    /// 데이터 없이 상태 문구만 있는 스냅숏(토큰 없음, 키링 실패 등).
    pub fn message(health: Health, message: impl Into<String>, limits: Limits, account_id: &str) -> Self {
        let message = message.into();
        let mut s = Self {
            health,
            summary: String::new(),
            workers: Vec::new(),
            totals: None,
            hours_start: None,
            kv: Section::empty(),
            workers_dev_subdomain: Section::empty(),
            custom_domains_error: None,
            problems: vec![message],
            fetched_at: None,
            refreshing: false,
            threshold_pct: limits.error_rate_pct,
            daily_limit: limits.daily_limit,
            account_id: account_id.to_string(),
        };
        s.summary = summary_line(&s);
        s
    }

    pub fn pending() -> Self {
        let mut s = Self::message(
            Health::Unconfigured,
            "불러오는 중…",
            Limits { error_rate_pct: 0.0, daily_limit: 0 },
            "",
        );
        s.problems.clear();
        s.refreshing = true;
        s.summary = "불러오는 중…".into();
        s
    }
}

fn rate_pct(errors: u64, requests: u64) -> f64 {
    if requests == 0 {
        0.0
    } else {
        errors as f64 * 100.0 / requests as f64
    }
}

fn hour_index(hours_start: DateTime<Utc>, t: DateTime<Utc>) -> Option<usize> {
    let diff = (t - hours_start).num_hours();
    (0..HOURS as i64).contains(&diff).then_some(diff as usize)
}

fn worker_metrics(m: &ScriptMetrics, hours_start: DateTime<Utc>) -> WorkerMetrics {
    let mut hourly_requests = vec![0; HOURS];
    let mut hourly_errors = vec![0; HOURS];
    for (t, (req, err)) in &m.hourly {
        if let Some(i) = hour_index(hours_start, *t) {
            hourly_requests[i] += req;
            hourly_errors[i] += err;
        }
    }
    let mut failures: Vec<Failure> = m
        .statuses
        .iter()
        .filter(|(s, n)| s.as_str() != "success" && **n > 0)
        .map(|(s, n)| Failure { status: s.clone(), requests: *n })
        .collect();
    failures.sort_by(|a, b| b.requests.cmp(&a.requests).then(a.status.cmp(&b.status)));
    WorkerMetrics {
        requests: m.requests,
        errors: m.errors,
        error_rate_pct: rate_pct(m.errors, m.requests),
        subrequests: m.subrequests,
        cpu_p50_ms: m.cpu_p50_us.map(|us| us / 1000.0),
        cpu_p99_ms: m.cpu_p99_us.map(|us| us / 1000.0),
        today_requests: m.today_requests,
        hourly_requests,
        hourly_errors,
        failures,
    }
}

fn worker_health(metrics: Option<&WorkerMetrics>, limits: Limits) -> Health {
    match metrics {
        Some(m) if m.errors > 0 && m.error_rate_pct >= limits.error_rate_pct => Health::Warning,
        Some(_) => Health::Ok,
        None => Health::Error,
    }
}

pub fn build_snapshot(fetched: Fetched, limits: Limits, account_id: &str, now: DateTime<Utc>) -> Snapshot {
    let hours_start = now.duration_trunc(Duration::hours(1)).unwrap_or(now) - Duration::hours(HOURS as i64 - 1);
    let mut problems = Vec::new();

    let scripts = match fetched.scripts {
        Ok(s) => Some(s),
        Err(e) => {
            problems.push(format!("Workers 목록을 가져오지 못했습니다: {e}"));
            None
        }
    };
    let analytics = match fetched.analytics {
        Ok(a) => Some(a),
        Err(e) => {
            problems.push(format!("분석 데이터를 가져오지 못했습니다: {e}"));
            None
        }
    };

    let mut domains_by_service: HashMap<String, Vec<String>> = HashMap::new();
    let custom_domains_error = match fetched.domains {
        Ok(list) => {
            for d in list {
                domains_by_service.entry(d.service).or_default().push(d.hostname);
            }
            None
        }
        Err(e) if e.is_auth() => Some("커스텀 도메인을 읽을 권한이 없습니다".to_string()),
        Err(e) => Some(e.to_string()),
    };

    // 목록 조회가 성공하면 그 목록이 기준. 실패했으면 분석 데이터에 나온 이름이라도 보여 준다.
    let mut base: Vec<ScriptInfo> = match (&scripts, &analytics) {
        (Some(s), _) => s.clone(),
        (None, Some(a)) => a
            .keys()
            .map(|name| ScriptInfo {
                name: name.clone(),
                created_on: None,
                modified_on: None,
                compatibility_date: None,
                usage_model: None,
                handlers: Vec::new(),
                has_assets: false,
                last_deployed_from: None,
            })
            .collect(),
        (None, None) => Vec::new(),
    };
    base.sort_by(|a, b| a.name.cmp(&b.name));

    let empty = ScriptMetrics::default();
    let mut workers: Vec<WorkerRow> = base
        .into_iter()
        .map(|s| {
            let metrics = analytics
                .as_ref()
                .map(|a| worker_metrics(a.get(&s.name).unwrap_or(&empty), hours_start));
            let health = worker_health(metrics.as_ref(), limits);
            let mut domains = domains_by_service.remove(&s.name).unwrap_or_default();
            domains.sort();
            WorkerRow {
                name: s.name,
                created_on: s.created_on,
                modified_on: s.modified_on,
                compatibility_date: s.compatibility_date,
                usage_model: s.usage_model,
                handlers: s.handlers,
                has_assets: s.has_assets,
                last_deployed_from: s.last_deployed_from,
                domains,
                metrics,
                health,
            }
        })
        .collect();

    // 경고 먼저, 그다음 요청 많은 순, 이름순.
    workers.sort_by(|a, b| {
        let warn = |w: &WorkerRow| w.health != Health::Warning;
        let req = |w: &WorkerRow| std::cmp::Reverse(w.metrics.as_ref().map(|m| m.requests).unwrap_or(0));
        (warn(a), req(a), &a.name).cmp(&(warn(b), req(b), &b.name))
    });

    let totals = analytics.as_ref().map(|_| {
        let mut t = Totals {
            requests: 0,
            errors: 0,
            error_rate_pct: 0.0,
            subrequests: 0,
            today_requests: 0,
            hourly_requests: vec![0; HOURS],
            hourly_errors: vec![0; HOURS],
        };
        for m in workers.iter().filter_map(|w| w.metrics.as_ref()) {
            t.requests += m.requests;
            t.errors += m.errors;
            t.subrequests += m.subrequests;
            t.today_requests += m.today_requests;
            for i in 0..HOURS {
                t.hourly_requests[i] += m.hourly_requests[i];
                t.hourly_errors[i] += m.hourly_errors[i];
            }
        }
        t.error_rate_pct = rate_pct(t.errors, t.requests);
        t
    });

    let warn_workers = workers.iter().filter(|w| w.health == Health::Warning).count();
    let mut health = if !problems.is_empty() {
        Health::Error
    } else if warn_workers > 0 {
        Health::Warning
    } else {
        Health::Ok
    };
    if let (Some(t), true) = (&totals, limits.daily_limit > 0) {
        let used = t.today_requests as f64 / limits.daily_limit as f64;
        if used >= 1.0 {
            problems.push(format!(
                "오늘(UTC) 요청이 일일 한도 {}건에 도달했습니다",
                fmt_count(limits.daily_limit)
            ));
            health = Health::Error;
        } else if used >= DAILY_WARN_RATIO && health == Health::Ok {
            health = Health::Warning;
        }
    }

    let mut snapshot = Snapshot {
        health,
        summary: String::new(),
        workers,
        totals,
        hours_start: Some(hours_start),
        kv: Section::from(fetched.kv, "토큰에 Workers KV Storage:Read 권한이 없어 KV 목록을 표시하지 않습니다"),
        workers_dev_subdomain: Section::from(fetched.subdomain, "workers.dev 서브도메인을 읽을 권한이 없습니다"),
        custom_domains_error,
        problems,
        fetched_at: Some(now),
        refreshing: false,
        threshold_pct: limits.error_rate_pct,
        daily_limit: limits.daily_limit,
        account_id: account_id.to_string(),
    };
    snapshot.summary = summary_line(&snapshot);
    snapshot
}

pub fn fmt_count(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub fn health_label(h: Health) -> &'static str {
    match h {
        Health::Ok => "정상",
        Health::Warning => "경고",
        Health::Error => "오류",
        Health::Unconfigured => "설정 필요",
    }
}

/// 트레이 메뉴 첫 줄·대시보드 머리말에 쓰는 한 줄 요약.
pub fn summary_line(s: &Snapshot) -> String {
    let label = health_label(s.health);
    match (&s.totals, s.problems.first()) {
        (Some(t), None) => {
            let warn = s.workers.iter().filter(|w| w.health == Health::Warning).count();
            let mut line = format!(
                "{label} · Workers {}개 · 24시간 요청 {} · 오류율 {:.1}%",
                s.workers.len(),
                fmt_count(t.requests),
                t.error_rate_pct
            );
            if warn > 0 {
                line.push_str(&format!(" · 경고 {warn}개"));
            }
            line
        }
        (_, Some(p)) => format!("{label} — {p}"),
        (None, None) => label.to_string(),
    }
}

/// Windows 트레이 툴팁은 128자 제한이 있어 잘라 쓴다.
pub fn tooltip(s: &Snapshot) -> String {
    const MAX: usize = 120;
    let text = format!("Cloudflare Workers\n{}", s.summary);
    if text.chars().count() <= MAX {
        text
    } else {
        let mut t: String = text.chars().take(MAX - 1).collect();
        t.push('…');
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> DateTime<Utc> {
        "2026-12-01T10:30:00Z".parse().unwrap()
    }

    fn script(name: &str) -> ScriptInfo {
        ScriptInfo {
            name: name.into(),
            created_on: None,
            modified_on: Some("2026-11-30T00:00:00Z".parse().unwrap()),
            compatibility_date: None,
            usage_model: None,
            handlers: vec!["fetch".into()],
            has_assets: false,
            last_deployed_from: None,
        }
    }

    fn metrics(req: u64, err: u64) -> ScriptMetrics {
        ScriptMetrics { requests: req, errors: err, today_requests: req / 2, ..Default::default() }
    }

    const LIMITS: Limits = Limits { error_rate_pct: 5.0, daily_limit: 0 };

    fn fetched(scripts: Vec<ScriptInfo>, analytics: Analytics) -> Fetched {
        Fetched {
            scripts: Ok(scripts),
            analytics: Ok(analytics),
            domains: Ok(vec![]),
            kv: Ok(vec![]),
            subdomain: Ok("me".into()),
        }
    }

    #[test]
    fn healthy_account() {
        let a = Analytics::from([("api".to_string(), metrics(1000, 10))]);
        let s = build_snapshot(fetched(vec![script("api"), script("idle")], a), LIMITS, "acc", now());
        assert_eq!(s.health, Health::Ok);
        let t = s.totals.as_ref().unwrap();
        assert_eq!((t.requests, t.errors), (1000, 10));
        assert!((t.error_rate_pct - 1.0).abs() < 1e-9);
        // 요청 없는 스크립트도 0으로 표시된다.
        let idle = s.workers.iter().find(|w| w.name == "idle").unwrap();
        assert_eq!(idle.metrics.as_ref().unwrap().requests, 0);
        assert_eq!(idle.health, Health::Ok);
        assert_eq!(s.summary, "정상 · Workers 2개 · 24시간 요청 1,000 · 오류율 1.0%");
    }

    #[test]
    fn worker_over_threshold_warns_and_sorts_first() {
        let a = Analytics::from([
            ("big".to_string(), metrics(10_000, 1)),
            ("flaky".to_string(), metrics(100, 20)),
        ]);
        let s = build_snapshot(fetched(vec![script("big"), script("flaky")], a), LIMITS, "acc", now());
        assert_eq!(s.health, Health::Warning);
        assert_eq!(s.workers[0].name, "flaky");
        assert_eq!(s.workers[0].health, Health::Warning);
        assert!(s.summary.ends_with("경고 1개"));
    }

    #[test]
    fn analytics_failure_is_error_but_keeps_script_list() {
        let f = Fetched {
            analytics: Err(ApiError::Auth { status: 403, message: "no".into() }),
            ..fetched(vec![script("api")], Analytics::new())
        };
        let s = build_snapshot(f, LIMITS, "acc", now());
        assert_eq!(s.health, Health::Error);
        assert_eq!(s.workers.len(), 1);
        assert!(s.workers[0].metrics.is_none());
        assert!(s.totals.is_none());
        assert!(s.problems[0].contains("분석 데이터"));
        assert!(s.summary.starts_with("오류 — "));
    }

    #[test]
    fn script_list_failure_falls_back_to_analytics_names() {
        let f = Fetched {
            scripts: Err(ApiError::Network("timeout".into())),
            ..fetched(vec![], Analytics::from([("api".to_string(), metrics(5, 0))]))
        };
        let s = build_snapshot(f, LIMITS, "acc", now());
        assert_eq!(s.health, Health::Error);
        assert_eq!(s.workers[0].name, "api");
    }

    #[test]
    fn optional_sections_do_not_change_health() {
        let f = Fetched {
            kv: Err(ApiError::Auth { status: 403, message: "x".into() }),
            domains: Err(ApiError::Api { status: 500, message: "boom".into() }),
            ..fetched(vec![script("api")], Analytics::new())
        };
        let s = build_snapshot(f, LIMITS, "acc", now());
        assert_eq!(s.health, Health::Ok);
        assert!(s.kv.error.as_deref().unwrap().contains("KV Storage:Read"));
        assert!(s.custom_domains_error.is_some());
    }

    #[test]
    fn hourly_buckets_align_to_last_24_hours() {
        let mut m = metrics(30, 3);
        m.hourly.insert("2026-12-01T10:00:00Z".parse().unwrap(), (10, 1)); // 마지막 버킷
        m.hourly.insert("2026-11-30T11:00:00Z".parse().unwrap(), (20, 2)); // 첫 버킷
        m.hourly.insert("2026-11-30T10:00:00Z".parse().unwrap(), (99, 9)); // 범위 밖
        let s = build_snapshot(
            fetched(vec![script("api")], Analytics::from([("api".to_string(), m)])),
            LIMITS,
            "acc",
            now(),
        );
        assert_eq!(s.hours_start.unwrap().to_rfc3339(), "2026-11-30T11:00:00+00:00");
        let wm = s.workers[0].metrics.as_ref().unwrap();
        assert_eq!(wm.hourly_requests.len(), HOURS);
        assert_eq!(wm.hourly_requests[0], 20);
        assert_eq!(wm.hourly_requests[HOURS - 1], 10);
        assert_eq!(wm.hourly_errors[HOURS - 1], 1);
    }

    #[test]
    fn failures_exclude_success_and_sort() {
        let mut m = metrics(100, 7);
        m.statuses = HashMap::from([
            ("success".to_string(), 93),
            ("exceededResources".to_string(), 2),
            ("scriptThrewException".to_string(), 5),
        ]);
        m.cpu_p50_us = Some(1500.0);
        let s = build_snapshot(
            fetched(vec![script("api")], Analytics::from([("api".to_string(), m)])),
            LIMITS,
            "acc",
            now(),
        );
        let wm = s.workers[0].metrics.as_ref().unwrap();
        assert_eq!(wm.failures[0], Failure { status: "scriptThrewException".into(), requests: 5 });
        assert_eq!(wm.failures.len(), 2);
        assert_eq!(wm.cpu_p50_ms, Some(1.5));
    }

    #[test]
    fn daily_limit_warning_and_error() {
        let limits = Limits { error_rate_pct: 5.0, daily_limit: 1000 };
        let mk = |today: u64| {
            let m = ScriptMetrics { requests: today, today_requests: today, ..Default::default() };
            build_snapshot(
                fetched(vec![script("api")], Analytics::from([("api".to_string(), m)])),
                limits,
                "acc",
                now(),
            )
        };
        assert_eq!(mk(500).health, Health::Ok);
        assert_eq!(mk(850).health, Health::Warning);
        let over = mk(1000);
        assert_eq!(over.health, Health::Error);
        assert!(over.problems[0].contains("1,000"));
    }

    #[test]
    fn custom_domains_attach_to_workers() {
        let f = Fetched {
            domains: Ok(vec![
                CustomDomain { hostname: "b.example.com".into(), service: "api".into(), environment: None },
                CustomDomain { hostname: "a.example.com".into(), service: "api".into(), environment: None },
            ]),
            ..fetched(vec![script("api")], Analytics::new())
        };
        let s = build_snapshot(f, LIMITS, "acc", now());
        assert_eq!(s.workers[0].domains, vec!["a.example.com", "b.example.com"]);
    }

    #[test]
    fn tooltip_is_truncated() {
        let long = "가".repeat(300);
        let s = Snapshot::message(Health::Error, long, LIMITS, "acc");
        let t = tooltip(&s);
        assert_eq!(t.chars().count(), 120);
        assert!(t.ends_with('…'));
    }

    #[test]
    fn count_formatting() {
        assert_eq!(fmt_count(0), "0");
        assert_eq!(fmt_count(999), "999");
        assert_eq!(fmt_count(1_000), "1,000");
        assert_eq!(fmt_count(1_234_567), "1,234,567");
    }
}
