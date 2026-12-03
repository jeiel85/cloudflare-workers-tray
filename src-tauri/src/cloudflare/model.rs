//! Cloudflare API 응답 타입과 파서. 네트워크 없이 테스트할 수 있도록
//! 모든 파서는 (HTTP 상태, 응답 본문) 만 받는 순수 함수다.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// API 호출 실패 사유. UI에 그대로 보여 주는 문구라 한국어로 적는다.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ApiError {
    #[error("인증 실패(HTTP {status}): {message} — 토큰 값과 권한을 확인하세요")]
    Auth { status: u16, message: String },
    #[error("Cloudflare API 오류(HTTP {status}): {message}")]
    Api { status: u16, message: String },
    #[error("GraphQL 오류: {0}")]
    GraphQl(String),
    #[error("네트워크 오류: {0}")]
    Network(String),
    #[error("응답 해석 실패: {0}")]
    Parse(String),
}

impl ApiError {
    pub fn is_auth(&self) -> bool {
        matches!(self, ApiError::Auth { .. })
    }
}

/// 인증·권한 문제를 뜻하는 Cloudflare REST 오류 코드.
const AUTH_ERROR_CODES: &[i64] = &[6003, 6111, 9106, 9109, 10000, 10001];

#[derive(Debug, Deserialize)]
struct CfMessage {
    #[serde(default)]
    code: i64,
    #[serde(default)]
    message: String,
}

#[derive(Debug, Deserialize)]
struct Envelope<T> {
    #[serde(default)]
    success: bool,
    // 일부 엔드포인트(`workers/domains` 등)는 성공 시 `"errors": null`을 보낸다.
    #[serde(default, deserialize_with = "null_as_default")]
    errors: Vec<CfMessage>,
    result: Option<T>,
}

fn null_as_default<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Option::<T>::deserialize(d).map(Option::unwrap_or_default)
}

fn snippet(body: &str) -> String {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return "(빈 응답)".to_string();
    }
    let mut s: String = trimmed.chars().take(200).collect();
    if trimmed.chars().count() > 200 {
        s.push('…');
    }
    s
}

/// REST v4 공통 봉투(`{success, errors, result}`)를 풀어 `result`를 돌려준다.
pub fn parse_envelope<T: DeserializeOwned>(status: u16, body: &str) -> Result<T, ApiError> {
    let auth_status = status == 401 || status == 403;
    let ok_status = (200..300).contains(&status);
    let envelope: Envelope<T> = match serde_json::from_str(body) {
        Ok(e) => e,
        Err(e) => {
            return Err(if auth_status {
                ApiError::Auth { status, message: snippet(body) }
            } else if !ok_status {
                ApiError::Api { status, message: snippet(body) }
            } else {
                ApiError::Parse(e.to_string())
            })
        }
    };
    if envelope.success && ok_status {
        return envelope
            .result
            .ok_or_else(|| ApiError::Parse("result 필드가 없습니다".into()));
    }
    let message = if envelope.errors.is_empty() {
        "알 수 없는 오류".to_string()
    } else {
        envelope
            .errors
            .iter()
            .map(|e| format!("{} ({})", e.message, e.code))
            .collect::<Vec<_>>()
            .join("; ")
    };
    let auth_code = envelope.errors.iter().any(|e| AUTH_ERROR_CODES.contains(&e.code));
    if auth_status || auth_code {
        Err(ApiError::Auth { status, message })
    } else {
        Err(ApiError::Api { status, message })
    }
}

// ---------------------------------------------------------------- 계정

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct Account {
    pub id: String,
    #[serde(default)]
    pub name: String,
}

// ---------------------------------------------------------------- 스크립트 목록

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct ScriptInfo {
    #[serde(rename(deserialize = "id"))]
    pub name: String,
    #[serde(default)]
    pub created_on: Option<DateTime<Utc>>,
    #[serde(default)]
    pub modified_on: Option<DateTime<Utc>>,
    #[serde(default)]
    pub compatibility_date: Option<String>,
    #[serde(default)]
    pub usage_model: Option<String>,
    #[serde(default)]
    pub handlers: Vec<String>,
    #[serde(default)]
    pub has_assets: bool,
    #[serde(default)]
    pub last_deployed_from: Option<String>,
}

// ---------------------------------------------------------------- KV · 커스텀 도메인

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct KvNamespace {
    pub id: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct CustomDomain {
    pub hostname: String,
    pub service: String,
    #[serde(default)]
    pub environment: Option<String>,
}

// ---------------------------------------------------------------- 스크립트 상세

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Binding {
    pub kind: String,
    pub name: String,
    /// 바인딩 대상(네임스페이스 ID, 버킷 이름, 서비스 이름 등). 비밀 값은 담지 않는다.
    pub target: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawSettings {
    #[serde(default)]
    bindings: Vec<serde_json::Map<String, serde_json::Value>>,
    #[serde(default)]
    compatibility_flags: Vec<String>,
    #[serde(default)]
    observability: Option<RawObservability>,
}

#[derive(Debug, Deserialize)]
struct RawObservability {
    #[serde(default)]
    enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ScriptSettings {
    pub bindings: Vec<Binding>,
    pub compatibility_flags: Vec<String>,
    pub observability: bool,
}

/// 바인딩 종류별로 "무엇에 묶였는지"를 보여 줄 필드. 값이 비밀일 수 있는
/// `secret_text`·`plain_text`의 `text`는 의도적으로 넣지 않는다.
const BINDING_TARGET_FIELDS: &[&str] = &[
    "namespace_id",
    "bucket_name",
    "service",
    "id",
    "database_id",
    "queue_name",
    "class_name",
    "index_name",
    "dataset",
    "workflow_name",
];

pub fn parse_script_settings(status: u16, body: &str) -> Result<ScriptSettings, ApiError> {
    let raw: RawSettings = parse_envelope(status, body)?;
    let bindings = raw
        .bindings
        .iter()
        .map(|b| {
            let get = |k: &str| b.get(k).and_then(|v| v.as_str()).map(str::to_string);
            Binding {
                kind: get("type").unwrap_or_else(|| "unknown".into()),
                name: get("name").unwrap_or_default(),
                target: BINDING_TARGET_FIELDS.iter().find_map(|k| get(k)),
            }
        })
        .collect();
    Ok(ScriptSettings {
        bindings,
        compatibility_flags: raw.compatibility_flags,
        observability: raw.observability.map(|o| o.enabled).unwrap_or(false),
    })
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct ScriptSubdomain {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub previews_enabled: bool,
}

#[derive(Debug, Deserialize)]
pub(crate) struct AccountSubdomain {
    pub subdomain: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct Schedule {
    pub cron: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Schedules {
    #[serde(default)]
    pub schedules: Vec<Schedule>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Deployment {
    pub id: String,
    pub created_on: Option<DateTime<Utc>>,
    pub source: Option<String>,
    pub author_email: Option<String>,
    pub message: Option<String>,
    pub versions: Vec<DeploymentVersion>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct DeploymentVersion {
    pub version_id: String,
    #[serde(default)]
    pub percentage: f64,
}

#[derive(Debug, Deserialize)]
struct RawDeployments {
    #[serde(default)]
    deployments: Vec<RawDeployment>,
}

#[derive(Debug, Deserialize)]
struct RawDeployment {
    id: String,
    #[serde(default)]
    created_on: Option<DateTime<Utc>>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    author_email: Option<String>,
    #[serde(default)]
    annotations: HashMap<String, serde_json::Value>,
    #[serde(default)]
    versions: Vec<DeploymentVersion>,
}

/// 최신 배포가 먼저 오도록 정렬해 돌려준다.
pub fn parse_deployments(status: u16, body: &str) -> Result<Vec<Deployment>, ApiError> {
    let raw: RawDeployments = parse_envelope(status, body)?;
    let mut list: Vec<Deployment> = raw
        .deployments
        .into_iter()
        .map(|d| Deployment {
            id: d.id,
            created_on: d.created_on,
            source: d.source,
            author_email: d.author_email,
            message: d
                .annotations
                .get("workers/message")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            versions: d.versions,
        })
        .collect();
    list.sort_by(|a, b| b.created_on.cmp(&a.created_on));
    Ok(list)
}

// ---------------------------------------------------------------- GraphQL 분석

/// 스크립트 하나의 분석 수치(조회 구간 전체).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ScriptMetrics {
    pub requests: u64,
    pub errors: u64,
    pub subrequests: u64,
    /// CPU 시간 중앙값(마이크로초).
    pub cpu_p50_us: Option<f64>,
    /// CPU 시간 99번째 백분위(마이크로초).
    pub cpu_p99_us: Option<f64>,
    /// 시간 버킷(UTC 정시) → (요청, 오류).
    pub hourly: HashMap<DateTime<Utc>, (u64, u64)>,
    /// 실행 결과 상태(success, scriptThrewException 등) → 요청 수.
    pub statuses: HashMap<String, u64>,
    /// 오늘(UTC 0시 이후) 요청 수.
    pub today_requests: u64,
}

pub type Analytics = HashMap<String, ScriptMetrics>;

#[derive(Debug, Deserialize)]
struct GqlResponse {
    data: Option<GqlData>,
    #[serde(default)]
    errors: Option<Vec<GqlError>>,
}

#[derive(Debug, Deserialize)]
struct GqlError {
    message: String,
}

#[derive(Debug, Deserialize)]
struct GqlData {
    viewer: Option<GqlViewer>,
}

#[derive(Debug, Deserialize)]
struct GqlViewer {
    #[serde(default)]
    accounts: Vec<GqlAccount>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlAccount {
    #[serde(default)]
    by_script: Vec<Row<SumFull, DimScript>>,
    #[serde(default)]
    by_hour: Vec<Row<SumReqErr, DimHour>>,
    #[serde(default)]
    by_status: Vec<Row<SumReq, DimStatus>>,
    #[serde(default)]
    today: Vec<Row<SumReq, DimScript>>,
}

#[derive(Debug, Deserialize)]
struct Row<S, D> {
    sum: S,
    #[serde(default = "Option::default")]
    quantiles: Option<Quantiles>,
    dimensions: D,
}

#[derive(Debug, Deserialize)]
struct SumFull {
    requests: u64,
    errors: u64,
    #[serde(default)]
    subrequests: u64,
}

#[derive(Debug, Deserialize)]
struct SumReqErr {
    requests: u64,
    errors: u64,
}

#[derive(Debug, Deserialize)]
struct SumReq {
    requests: u64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Quantiles {
    cpu_time_p50: Option<f64>,
    cpu_time_p99: Option<f64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DimScript {
    script_name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DimHour {
    script_name: String,
    datetime_hour: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DimStatus {
    script_name: String,
    status: String,
}

fn looks_like_auth(message: &str) -> bool {
    let m = message.to_ascii_lowercase();
    m.contains("authenticat") || m.contains("not authorized") || m.contains("authz") || m.contains("permission")
}

pub fn parse_analytics(status: u16, body: &str) -> Result<Analytics, ApiError> {
    let auth_status = status == 401 || status == 403;
    let resp: GqlResponse = match serde_json::from_str(body) {
        Ok(r) => r,
        Err(e) => {
            return Err(if auth_status {
                ApiError::Auth { status, message: snippet(body) }
            } else if !(200..300).contains(&status) {
                ApiError::Api { status, message: snippet(body) }
            } else {
                ApiError::Parse(e.to_string())
            })
        }
    };
    if let Some(errors) = resp.errors.filter(|e| !e.is_empty()) {
        let message = errors.iter().map(|e| e.message.as_str()).collect::<Vec<_>>().join("; ");
        return Err(if auth_status || looks_like_auth(&message) {
            ApiError::Auth { status, message }
        } else {
            ApiError::GraphQl(message)
        });
    }
    if auth_status {
        return Err(ApiError::Auth { status, message: snippet(body) });
    }
    // 429(요청 한도)·5xx가 GraphQL `errors` 없이 JSON으로 오면, 아래의 "데이터가 비어 있음"으로
    // 떨어져 계정 ID·권한 문제로 잘못 안내하게 된다. HTTP 상태를 그대로 알린다.
    if !(200..300).contains(&status) {
        return Err(ApiError::Api { status, message: snippet(body) });
    }
    let account = resp
        .data
        .and_then(|d| d.viewer)
        .and_then(|v| v.accounts.into_iter().next())
        .ok_or_else(|| {
            ApiError::GraphQl("계정 분석 데이터가 비어 있습니다 — 계정 ID와 Account Analytics:Read 권한을 확인하세요".into())
        })?;

    let mut out: Analytics = HashMap::new();
    for row in account.by_script {
        let m = out.entry(row.dimensions.script_name).or_default();
        m.requests += row.sum.requests;
        m.errors += row.sum.errors;
        m.subrequests += row.sum.subrequests;
        if let Some(q) = row.quantiles {
            m.cpu_p50_us = q.cpu_time_p50.or(m.cpu_p50_us);
            m.cpu_p99_us = q.cpu_time_p99.or(m.cpu_p99_us);
        }
    }
    for row in account.by_hour {
        let m = out.entry(row.dimensions.script_name).or_default();
        let bucket = m.hourly.entry(row.dimensions.datetime_hour).or_default();
        bucket.0 += row.sum.requests;
        bucket.1 += row.sum.errors;
    }
    for row in account.by_status {
        let m = out.entry(row.dimensions.script_name).or_default();
        *m.statuses.entry(row.dimensions.status).or_default() += row.sum.requests;
    }
    for row in account.today {
        out.entry(row.dimensions.script_name).or_default().today_requests += row.sum.requests;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_parse_success() {
        let body = r#"{"success":true,"errors":[],"messages":[],"result":[
            {"id":"api","created_on":"2026-01-02T03:04:05.123456Z","modified_on":"2026-11-30T10:00:00Z",
             "compatibility_date":"2026-01-01","usage_model":"standard","handlers":["fetch","scheduled"],
             "has_assets":false,"last_deployed_from":"wrangler","etag":"x"},
            {"id":"bare"}]}"#;
        let scripts: Vec<ScriptInfo> = parse_envelope(200, body).unwrap();
        assert_eq!(scripts.len(), 2);
        assert_eq!(scripts[0].name, "api");
        assert_eq!(scripts[0].handlers, vec!["fetch", "scheduled"]);
        assert_eq!(
            scripts[0].modified_on.unwrap().to_rfc3339(),
            "2026-11-30T10:00:00+00:00"
        );
        assert_eq!(scripts[1].modified_on, None);
        assert!(scripts[1].handlers.is_empty());
    }

    #[test]
    fn envelope_auth_error_by_status() {
        let body = r#"{"success":false,"errors":[{"code":10000,"message":"Authentication error"}],"result":null}"#;
        let err = parse_envelope::<Vec<ScriptInfo>>(403, body).unwrap_err();
        assert!(err.is_auth());
        assert!(err.to_string().contains("Authentication error (10000)"));
    }

    #[test]
    fn envelope_auth_error_by_code_on_400() {
        let body = r#"{"success":false,"errors":[{"code":6003,"message":"Invalid request headers"}],"result":null}"#;
        assert!(parse_envelope::<Vec<ScriptInfo>>(400, body).unwrap_err().is_auth());
    }

    #[test]
    fn envelope_non_json_error_body() {
        let err = parse_envelope::<Vec<ScriptInfo>>(502, "<html>Bad gateway</html>").unwrap_err();
        assert_eq!(
            err,
            ApiError::Api { status: 502, message: "<html>Bad gateway</html>".into() }
        );
    }

    #[test]
    fn envelope_null_errors_on_success() {
        // 실제 `GET /accounts/{id}/workers/domains` 응답(커스텀 도메인 없음)의 형태.
        let body = r#"{"result":[],"success":true,"errors":null,"messages":null,
            "result_info":{"page":1,"per_page":0,"count":0,"total_count":0}}"#;
        let r: Vec<CustomDomain> = parse_envelope(200, body).unwrap();
        assert!(r.is_empty());
    }

    #[test]
    fn envelope_other_api_error() {
        let body = r#"{"success":false,"errors":[{"code":7003,"message":"Could not route"}],"result":null}"#;
        let err = parse_envelope::<Vec<ScriptInfo>>(404, body).unwrap_err();
        assert!(matches!(err, ApiError::Api { status: 404, .. }));
    }

    #[test]
    fn envelope_malformed_success_is_parse_error() {
        let err = parse_envelope::<Vec<ScriptInfo>>(200, "{not json").unwrap_err();
        assert!(matches!(err, ApiError::Parse(_)));
    }

    #[test]
    fn settings_hide_secret_values() {
        let body = r#"{"success":true,"errors":[],"result":{
            "bindings":[
              {"type":"kv_namespace","name":"QALAB","namespace_id":"abc"},
              {"type":"secret_text","name":"API_KEY"},
              {"type":"plain_text","name":"MODE","text":"prod"},
              {"type":"service","name":"AUTH","service":"auth-worker","environment":"production"}
            ],
            "compatibility_flags":["nodejs_compat"],
            "observability":{"enabled":true}}}"#;
        let s = parse_script_settings(200, body).unwrap();
        assert_eq!(s.bindings.len(), 4);
        assert_eq!(s.bindings[0].target.as_deref(), Some("abc"));
        assert_eq!(s.bindings[1].target, None);
        assert_eq!(s.bindings[2].target, None, "plain_text 값은 노출하지 않는다");
        assert_eq!(s.bindings[3].target.as_deref(), Some("auth-worker"));
        assert!(s.observability);
        assert_eq!(s.compatibility_flags, vec!["nodejs_compat"]);
    }

    #[test]
    fn deployments_sorted_newest_first_with_message() {
        let body = r#"{"success":true,"errors":[],"result":{"deployments":[
            {"id":"d1","created_on":"2026-11-01T00:00:00Z","source":"wrangler","strategy":"percentage",
             "versions":[{"version_id":"v1","percentage":100.0}]},
            {"id":"d2","created_on":"2026-11-20T00:00:00Z","source":"dash","author_email":"a@example.com",
             "annotations":{"workers/message":"hotfix"},
             "versions":[{"version_id":"v2","percentage":90.0},{"version_id":"v1","percentage":10.0}]}]}}"#;
        let list = parse_deployments(200, body).unwrap();
        assert_eq!(list[0].id, "d2");
        assert_eq!(list[0].message.as_deref(), Some("hotfix"));
        assert_eq!(list[0].versions.len(), 2);
        assert_eq!(list[1].message, None);
    }

    const ANALYTICS_OK: &str = r#"{"data":{"viewer":{"accounts":[{
        "byScript":[
          {"sum":{"requests":1000,"errors":10,"subrequests":50},"quantiles":{"cpuTimeP50":1200.5,"cpuTimeP99":9000.0},"dimensions":{"scriptName":"api"}},
          {"sum":{"requests":5,"errors":0,"subrequests":0},"quantiles":{"cpuTimeP50":300.0,"cpuTimeP99":800.0},"dimensions":{"scriptName":"cron"}}
        ],
        "byHour":[
          {"sum":{"requests":600,"errors":4},"dimensions":{"scriptName":"api","datetimeHour":"2026-12-01T00:00:00Z"}},
          {"sum":{"requests":400,"errors":6},"dimensions":{"scriptName":"api","datetimeHour":"2026-12-01T01:00:00Z"}}
        ],
        "byStatus":[
          {"sum":{"requests":990},"dimensions":{"scriptName":"api","status":"success"}},
          {"sum":{"requests":10},"dimensions":{"scriptName":"api","status":"scriptThrewException"}}
        ],
        "today":[{"sum":{"requests":700},"dimensions":{"scriptName":"api"}}]
    }]}},"errors":null}"#;

    #[test]
    fn analytics_parse_success() {
        let a = parse_analytics(200, ANALYTICS_OK).unwrap();
        let api = &a["api"];
        assert_eq!((api.requests, api.errors, api.subrequests), (1000, 10, 50));
        assert_eq!(api.cpu_p50_us, Some(1200.5));
        assert_eq!(api.hourly.len(), 2);
        let h1: DateTime<Utc> = "2026-12-01T01:00:00Z".parse().unwrap();
        assert_eq!(api.hourly[&h1], (400, 6));
        assert_eq!(api.statuses["scriptThrewException"], 10);
        assert_eq!(api.today_requests, 700);
        assert_eq!(a["cron"].requests, 5);
        assert_eq!(a["cron"].today_requests, 0);
    }

    #[test]
    fn analytics_graphql_auth_error() {
        let body = r#"{"data":null,"errors":[{"message":"not authorized for that account","path":["viewer"]}]}"#;
        assert!(parse_analytics(200, body).unwrap_err().is_auth());
    }

    #[test]
    fn analytics_graphql_other_error() {
        let body = r#"{"data":null,"errors":[{"message":"cannot request data older than 2678400s"}]}"#;
        assert!(matches!(parse_analytics(200, body).unwrap_err(), ApiError::GraphQl(_)));
    }

    #[test]
    fn analytics_empty_accounts_is_error() {
        let body = r#"{"data":{"viewer":{"accounts":[]}},"errors":null}"#;
        assert!(matches!(parse_analytics(200, body).unwrap_err(), ApiError::GraphQl(_)));
    }

    #[test]
    fn analytics_http_error_with_json_but_no_graphql_errors() {
        let body = r#"{"success":false,"errors":[],"messages":[],"result":null}"#;
        assert_eq!(
            parse_analytics(429, body).unwrap_err(),
            ApiError::Api { status: 429, message: body.into() }
        );
        let err = parse_analytics(503, r#"{"data":null}"#).unwrap_err();
        assert!(matches!(err, ApiError::Api { status: 503, .. }), "{err:?}");
    }

    #[test]
    fn analytics_http_401_without_json() {
        assert!(parse_analytics(401, "").unwrap_err().is_auth());
    }
}
