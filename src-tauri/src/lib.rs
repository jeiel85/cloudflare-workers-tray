//! 앱 셸: Tauri 빌더, 공유 상태, 주기 새로고침 루프, 웹뷰 IPC 명령.
//! 데이터를 가져오고(cloudflare) 집계하는(status) 일은 각 모듈에 맡기고,
//! 여기서는 순서를 정하고 결과를 트레이·창에 전달하기만 한다.

mod cloudflare;
mod settings;
mod status;
mod tray;

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use chrono::{DurationRound, Utc};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};
use tauri_plugin_autostart::ManagerExt as _;
use tauri_plugin_opener::OpenerExt as _;
use tokio::sync::Notify;

use cloudflare::{ApiError, Client};
use settings::Settings;
use status::{Health, Limits, Section, Snapshot};

const SNAPSHOT_EVENT: &str = "snapshot";

struct AppState {
    settings: Mutex<Settings>,
    snapshot: Mutex<Snapshot>,
    /// 설정 파일이 깨졌을 때의 경고. 설정을 다시 저장하면 지운다.
    config_warning: Mutex<Option<String>>,
    config_path: PathBuf,
    wake: Notify,
}

fn limits(s: &Settings) -> Limits {
    Limits { error_rate_pct: s.error_rate_threshold_pct, daily_limit: s.daily_request_limit }
}

pub(crate) fn show_dashboard(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        if let Err(e) = w.show().and_then(|_| w.set_focus()) {
            eprintln!("대시보드 창을 띄우지 못했습니다: {e}");
        }
    }
}

pub(crate) fn request_refresh(app: &AppHandle) {
    app.state::<AppState>().wake.notify_one();
}

fn publish(app: &AppHandle, snapshot: Snapshot) {
    tray::update(app, &snapshot);
    if let Err(e) = app.emit(SNAPSHOT_EVENT, &snapshot) {
        eprintln!("스냅숏 전달 실패: {e}");
    }
    *app.state::<AppState>().snapshot.lock().unwrap() = snapshot;
}

/// 토큰과 계정 ID를 준비한다. 실패하면 그대로 화면에 띄울 스냅숏을 돌려준다.
async fn prepare(app: &AppHandle, settings: &Settings) -> Result<(Client, String), Snapshot> {
    let lim = limits(settings);
    let token = match settings::load_token() {
        // 이전 버전이 검사 없이 저장한 토큰도 여기서 걸러, 요청마다 원인 모를 오류가 나지 않게 한다.
        Ok(Some(t)) => match settings::check_token(&t) {
            Ok(valid) => valid.to_string(),
            Err(e) => {
                return Err(Snapshot::message(
                    Health::Error,
                    format!("저장된 API 토큰을 쓸 수 없습니다 — {e}"),
                    lim,
                    &settings.account_id,
                ))
            }
        },
        Ok(None) => {
            return Err(Snapshot::message(
                Health::Unconfigured,
                "API 토큰이 없습니다. 대시보드 창 아래 설정에서 토큰을 입력하세요.",
                lim,
                &settings.account_id,
            ))
        }
        Err(e) => {
            return Err(Snapshot::message(
                Health::Error,
                format!("자격 증명 관리자에서 토큰을 읽지 못했습니다: {e}"),
                lim,
                &settings.account_id,
            ))
        }
    };
    let client = Client::new(token)
        .map_err(|e| Snapshot::message(Health::Error, e.to_string(), lim, &settings.account_id))?;
    if !settings.account_id.is_empty() {
        return Ok((client, settings.account_id.clone()));
    }
    match client.accounts().await {
        Ok(accounts) if accounts.len() == 1 => {
            let id = accounts[0].id.to_ascii_lowercase();
            let state = app.state::<AppState>();
            let updated = {
                let mut current = state.settings.lock().unwrap();
                if current.account_id.is_empty() {
                    current.account_id = id.clone();
                }
                current.clone()
            };
            if let Err(e) = settings::save(&state.config_path, &updated) {
                eprintln!("자동 확인한 계정 ID를 저장하지 못했습니다: {e}");
            }
            Ok((client, id))
        }
        Ok(accounts) if accounts.is_empty() => Err(Snapshot::message(
            Health::Error,
            "토큰으로 접근할 수 있는 계정이 없습니다. 토큰의 계정 범위를 확인하세요.",
            lim,
            "",
        )),
        Ok(accounts) => Err(Snapshot::message(
            Health::Unconfigured,
            format!("토큰이 계정 {}개에 접근합니다. 설정에서 계정 ID를 입력하세요.", accounts.len()),
            lim,
            "",
        )),
        Err(e) => Err(Snapshot::message(
            Health::Error,
            format!("계정 ID를 자동으로 확인하지 못했습니다({e}). 설정에서 계정 ID를 직접 입력하세요."),
            lim,
            "",
        )),
    }
}

async fn refresh(app: &AppHandle) {
    let state = app.state::<AppState>();
    let in_progress = {
        let mut s = state.snapshot.lock().unwrap().clone();
        s.refreshing = true;
        s
    };
    publish(app, in_progress);

    let settings = state.settings.lock().unwrap().clone();
    let mut snapshot = match prepare(app, &settings).await {
        Err(s) => s,
        Ok((client, account)) => {
            let now = Utc::now();
            let today = now.duration_trunc(chrono::Duration::days(1)).unwrap_or(now);
            let (scripts, analytics, domains, kv, subdomain) = tokio::join!(
                client.scripts(&account),
                client.analytics(&account, now - chrono::Duration::hours(24), now, today),
                client.custom_domains(&account),
                client.kv_namespaces(&account),
                client.account_subdomain(&account),
            );
            let fetched = status::Fetched { scripts, analytics, domains, kv, subdomain };
            status::build_snapshot(fetched, limits(&settings), &account, now)
        }
    };
    if let Some(w) = state.config_warning.lock().unwrap().clone() {
        snapshot.problems.push(w);
        if snapshot.health == Health::Ok {
            snapshot.health = Health::Warning;
        }
        snapshot.summary = status::summary_line(&snapshot);
    }
    publish(app, snapshot);
}

async fn poll_loop(app: AppHandle) {
    loop {
        refresh(&app).await;
        let minutes = app.state::<AppState>().settings.lock().unwrap().refresh_minutes;
        let wake = &app.state::<AppState>().wake;
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(u64::from(minutes) * 60)) => {}
            _ = wake.notified() => {}
        }
    }
}

// ------------------------------------------------------------------ IPC 명령

#[derive(Serialize)]
struct SettingsView {
    settings: Settings,
    has_token: bool,
    token_error: Option<String>,
    autostart: bool,
    autostart_error: Option<String>,
}

fn settings_view(app: &AppHandle, state: &AppState) -> SettingsView {
    let (has_token, token_error) = match settings::load_token() {
        Ok(t) => (t.is_some(), None),
        Err(e) => (false, Some(e)),
    };
    let (autostart, autostart_error) = match app.autolaunch().is_enabled() {
        Ok(v) => (v, None),
        Err(e) => (false, Some(e.to_string())),
    };
    SettingsView {
        settings: state.settings.lock().unwrap().clone(),
        has_token,
        token_error,
        autostart,
        autostart_error,
    }
}

#[tauri::command]
fn get_snapshot(state: State<'_, AppState>) -> Snapshot {
    state.snapshot.lock().unwrap().clone()
}

#[tauri::command]
fn get_settings(app: AppHandle, state: State<'_, AppState>) -> SettingsView {
    settings_view(&app, &state)
}

#[tauri::command]
fn save_settings(app: AppHandle, state: State<'_, AppState>, settings: Settings) -> Result<SettingsView, String> {
    let settings = settings.normalized();
    settings.validate()?;
    settings::save(&state.config_path, &settings)?;
    *state.settings.lock().unwrap() = settings;
    *state.config_warning.lock().unwrap() = None;
    state.wake.notify_one();
    Ok(settings_view(&app, &state))
}

#[tauri::command]
fn save_token(app: AppHandle, state: State<'_, AppState>, token: String) -> Result<SettingsView, String> {
    settings::store_token(&token)?;
    state.wake.notify_one();
    Ok(settings_view(&app, &state))
}

#[tauri::command]
fn delete_token(app: AppHandle, state: State<'_, AppState>) -> Result<SettingsView, String> {
    settings::delete_token()?;
    state.wake.notify_one();
    Ok(settings_view(&app, &state))
}

#[tauri::command]
fn set_autostart(app: AppHandle, state: State<'_, AppState>, enabled: bool) -> Result<SettingsView, String> {
    let launcher = app.autolaunch();
    let result = if enabled { launcher.enable() } else { launcher.disable() };
    result.map_err(|e| format!("자동 실행 설정을 바꾸지 못했습니다: {e}"))?;
    Ok(settings_view(&app, &state))
}

#[tauri::command]
fn refresh_now(state: State<'_, AppState>) {
    state.wake.notify_one();
}

#[derive(Serialize)]
struct WorkerDetail {
    settings: Section<cloudflare::ScriptSettings>,
    subdomain: Section<cloudflare::ScriptSubdomain>,
    schedules: Section<Vec<cloudflare::Schedule>>,
    deployments: Section<Vec<cloudflare::Deployment>>,
}

/// 펼친 스크립트 하나의 상세(바인딩·workers.dev·크론·배포 이력)를 그때그때 가져온다.
#[tauri::command]
async fn worker_detail(app: AppHandle, name: String) -> Result<WorkerDetail, String> {
    let settings = app.state::<AppState>().settings.lock().unwrap().clone();
    let (client, account) = prepare(&app, &settings)
        .await
        .map_err(|s| s.problems.first().cloned().unwrap_or_else(|| s.summary.clone()))?;
    let (s, sub, sch, dep) = tokio::join!(
        client.script_settings(&account, &name),
        client.script_subdomain(&account, &name),
        client.schedules(&account, &name),
        client.deployments(&account, &name),
    );
    let deny = "토큰에 이 정보를 읽을 권한이 없습니다";
    let dep: Result<_, ApiError> = dep.map(|mut d| {
        d.truncate(10);
        d
    });
    Ok(WorkerDetail {
        settings: Section::from(s, deny),
        subdomain: Section::from(sub, deny),
        schedules: Section::from(sch, deny),
        deployments: Section::from(dep, deny),
    })
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Link {
    TokenPage,
    Dashboard,
    Worker { name: String },
    Host { host: String },
}

fn is_safe_label(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
}

/// 미리 정한 형태의 링크만 연다(임의 URL 실행 방지).
#[tauri::command]
fn open_link(app: AppHandle, state: State<'_, AppState>, link: Link) -> Result<(), String> {
    let account = state.settings.lock().unwrap().account_id.clone();
    let url = match link {
        Link::TokenPage => "https://dash.cloudflare.com/profile/api-tokens".to_string(),
        Link::Dashboard if is_safe_label(&account) => {
            format!("https://dash.cloudflare.com/{account}/workers-and-pages")
        }
        Link::Worker { name } if is_safe_label(&account) && is_safe_label(&name) => {
            format!("https://dash.cloudflare.com/{account}/workers/services/view/{name}/production")
        }
        Link::Host { host } if is_safe_label(&host) && host.contains('.') => format!("https://{host}"),
        _ => return Err("열 수 없는 링크입니다".into()),
    };
    app.opener().open_url(url, None::<&str>).map_err(|e| e.to_string())
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| show_dashboard(app)))
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let config_path = app.path().app_config_dir()?.join("settings.json");
            let (settings, config_warning) = settings::load(&config_path);
            app.manage(AppState {
                settings: Mutex::new(settings),
                snapshot: Mutex::new(Snapshot::pending()),
                config_warning: Mutex::new(config_warning),
                config_path,
                wake: Notify::new(),
            });
            tray::create(app.handle())?;
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(poll_loop(handle));
            Ok(())
        })
        .on_window_event(|window, event| {
            // 창을 닫아도 앱은 트레이에 남는다. 종료는 트레이 메뉴에서.
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_snapshot,
            get_settings,
            save_settings,
            save_token,
            delete_token,
            set_autostart,
            refresh_now,
            worker_detail,
            open_link,
        ])
        .run(tauri::generate_context!())
        .expect("Tauri 앱 실행 실패");
}
