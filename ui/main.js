"use strict";

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const $ = (id) => document.getElementById(id);
const HEALTH_LABEL = { ok: "정상", warning: "경고", error: "오류", unconfigured: "설정 필요" };
const STATUS_LABEL = {
  scriptThrewException: "스크립트 예외",
  exceededResources: "리소스 초과",
  exceededCpu: "CPU 한도 초과",
  exceededMemory: "메모리 한도 초과",
  clientDisconnected: "클라이언트 연결 끊김",
  internalError: "내부 오류",
  responseStreamDisconnected: "응답 스트림 끊김",
  loadSharded: "로드 샤딩",
  unknown: "알 수 없음",
};
const BINDING_LABEL = {
  kv_namespace: "KV",
  r2_bucket: "R2",
  d1: "D1",
  durable_object_namespace: "Durable Object",
  service: "서비스",
  queue: "Queue",
  secret_text: "Secret",
  plain_text: "변수",
  json: "JSON",
  analytics_engine: "Analytics Engine",
  ai: "Workers AI",
  vectorize: "Vectorize",
  hyperdrive: "Hyperdrive",
  browser: "Browser",
  assets: "Assets",
  workflow: "Workflow",
  version_metadata: "버전 메타데이터",
};

let snapshot = null;
const openWorkers = new Set();
const detailCache = new Map();

/** 요소를 만든다. 문자열 자식은 textContent로 넣어 HTML 주입을 막는다. */
function h(tag, attrs = {}, ...children) {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (v == null || v === false) continue;
    if (k === "class") el.className = v;
    else if (k.startsWith("on")) el.addEventListener(k.slice(2), v);
    else el.setAttribute(k, v === true ? "" : v);
  }
  for (const c of children.flat()) {
    if (c == null || c === false) continue;
    el.append(c instanceof Node ? c : document.createTextNode(String(c)));
  }
  return el;
}

const SVG_NS = "http://www.w3.org/2000/svg";
function s(tag, attrs = {}, ...children) {
  const el = document.createElementNS(SVG_NS, tag);
  for (const [k, v] of Object.entries(attrs)) el.setAttribute(k, v);
  for (const c of children.flat()) if (c) el.append(c);
  return el;
}

const nf = new Intl.NumberFormat("ko-KR");
const num = (n) => (n == null ? "–" : nf.format(n));
function compact(n) {
  if (n == null) return "–";
  if (n < 10_000) return nf.format(n);
  if (n < 100_000_000) return `${(n / 10_000).toFixed(n < 100_000 ? 1 : 0)}만`;
  return `${(n / 100_000_000).toFixed(1)}억`;
}
const pct = (p) => (p == null ? "–" : `${p < 10 && p > 0 ? p.toFixed(2) : p.toFixed(1)}%`);
const ms = (v) => (v == null ? "–" : v < 10 ? `${v.toFixed(2)}ms` : `${v.toFixed(0)}ms`);

function relTime(iso) {
  if (!iso) return "–";
  const diff = (Date.now() - new Date(iso).getTime()) / 1000;
  if (diff < 60) return "방금";
  if (diff < 3600) return `${Math.floor(diff / 60)}분 전`;
  if (diff < 86400) return `${Math.floor(diff / 3600)}시간 전`;
  if (diff < 86400 * 30) return `${Math.floor(diff / 86400)}일 전`;
  return new Date(iso).toLocaleDateString("ko-KR");
}
const fullTime = (iso) => (iso ? new Date(iso).toLocaleString("ko-KR") : "");

function toast(msg) {
  const t = $("toast");
  t.textContent = msg;
  t.hidden = false;
  clearTimeout(toast.timer);
  toast.timer = setTimeout(() => (t.hidden = true), 3200);
}

function openLink(link) {
  invoke("open_link", { link }).catch((e) => toast(String(e)));
}

// ------------------------------------------------------------------ 렌더링

function render(snap) {
  snapshot = snap;
  document.body.classList.toggle("refreshing", snap.refreshing);
  $("refresh").disabled = snap.refreshing;

  const pill = $("health");
  pill.className = `pill h-${snap.health}`;
  pill.textContent = snap.refreshing && !snap.fetched_at ? "불러오는 중" : HEALTH_LABEL[snap.health];
  $("fetched").textContent = snap.fetched_at
    ? `${relTime(snap.fetched_at)} 갱신 · ${new Date(snap.fetched_at).toLocaleTimeString("ko-KR")}`
    : "";
  $("fetched").title = fullTime(snap.fetched_at);
  $("account").textContent = snap.account_id ? `계정 ${snap.account_id.slice(0, 8)}…` : "";
  $("open-dash").hidden = !snap.account_id;

  renderProblems(snap);
  renderKpis(snap);
  renderChart(snap);
  renderWorkers(snap);
  renderKv(snap);
}

function renderProblems(snap) {
  const box = $("problems");
  box.replaceChildren();
  box.hidden = snap.problems.length === 0;
  box.classList.toggle("unconfigured", snap.health === "unconfigured");
  for (const p of snap.problems) box.append(h("p", {}, p));
  if (snap.health === "unconfigured" || snap.problems.some((p) => p.includes("토큰"))) {
    box.append(h("button", { class: "primary", onclick: openSettings }, "설정 열기"));
  }
}

function renderKpis(snap) {
  const t = snap.totals;
  $("kpi-requests").textContent = t ? compact(t.requests) : "–";
  $("kpi-requests").title = t ? num(t.requests) : "";
  $("kpi-requests-sub").textContent = t ? `서브요청 ${compact(t.subrequests)}` : "";

  const errEl = $("kpi-errors");
  errEl.textContent = t ? pct(t.error_rate_pct) : "–";
  errEl.className = "kpi-value" + (t && t.errors > 0 && t.error_rate_pct >= snap.threshold_pct ? " h-warning" : "");
  $("kpi-errors-sub").textContent = t ? `오류 ${num(t.errors)}건 · 경고 기준 ${snap.threshold_pct}%` : "";

  $("kpi-today").textContent = t ? compact(t.today_requests) : "–";
  const meter = $("kpi-today-meter");
  if (t && snap.daily_limit > 0) {
    const ratio = t.today_requests / snap.daily_limit;
    meter.hidden = false;
    meter.className = "meter" + (ratio >= 1 ? " err" : ratio >= 0.8 ? " warn" : "");
    meter.firstElementChild.style.width = `${Math.min(100, ratio * 100).toFixed(1)}%`;
    $("kpi-today-sub").textContent = `일일 한도 ${num(snap.daily_limit)}의 ${(ratio * 100).toFixed(1)}%`;
  } else {
    meter.hidden = true;
    $("kpi-today-sub").textContent = t ? "UTC 0시 기준" : "";
  }

  const warn = snap.workers.filter((w) => w.health === "warning").length;
  $("kpi-workers").textContent = snap.fetched_at || snap.workers.length ? String(snap.workers.length) : "–";
  const sub = snap.workers_dev_subdomain.data ? `${snap.workers_dev_subdomain.data}.workers.dev` : "";
  $("kpi-workers-sub").textContent = [warn ? `경고 ${warn}개` : "", sub].filter(Boolean).join(" · ");
}

function hourLabel(startIso, i) {
  const d = new Date(new Date(startIso).getTime() + i * 3600_000);
  return `${String(d.getHours()).padStart(2, "0")}시`;
}

function renderChart(snap) {
  const box = $("chart");
  const axis = $("chart-axis");
  box.replaceChildren();
  axis.replaceChildren();
  const t = snap.totals;
  if (!t || !snap.hours_start) {
    box.append(h("p", { class: "empty muted" }, snap.refreshing ? "불러오는 중…" : "데이터 없음"));
    return;
  }
  const W = 960, H = 150, n = t.hourly_requests.length, gap = 4;
  const bw = (W - gap * (n - 1)) / n;
  const max = Math.max(1, ...t.hourly_requests);
  const svg = s("svg", { viewBox: `0 0 ${W} ${H}`, preserveAspectRatio: "none" });
  t.hourly_requests.forEach((req, i) => {
    const x = i * (bw + gap);
    const bh = req ? Math.max(2, (req / max) * (H - 4)) : 0;
    const eh = t.hourly_errors[i] ? Math.max(2, (t.hourly_errors[i] / max) * (H - 4)) : 0;
    const title = s("title");
    title.textContent = `${hourLabel(snap.hours_start, i)} · 요청 ${num(req)} · 오류 ${num(t.hourly_errors[i])}`;
    svg.append(
      s("g", { class: "col" },
        title,
        s("rect", { class: "bar", x, y: 0, width: bw, height: H, rx: 4, opacity: req ? 1 : 0.35 }),
        bh ? s("rect", { class: "bar-top", x, y: H - bh, width: bw, height: bh, rx: 3 }) : null,
        eh ? s("rect", { class: "bar-err", x, y: H - eh, width: bw, height: eh, rx: 3 }) : null,
      ),
    );
  });
  box.append(svg);
  for (const i of [0, 6, 12, 18, n - 1]) axis.append(h("span", {}, i === n - 1 ? "지금" : hourLabel(snap.hours_start, i)));
}

function sparkline(values) {
  const W = 120, H = 28;
  const max = Math.max(1, ...values);
  const step = W / (values.length - 1);
  const pts = values.map((v, i) => [i * step, H - 2 - (v / max) * (H - 4)]);
  const line = pts.map(([x, y], i) => `${i ? "L" : "M"}${x.toFixed(1)},${y.toFixed(1)}`).join("");
  return s("svg", { class: "spark", viewBox: `0 0 ${W} ${H}`, preserveAspectRatio: "none" },
    s("path", { class: "area", d: `${line}L${W},${H}L0,${H}Z` }),
    s("path", { class: "line", d: line }),
  );
}

function renderWorkers(snap) {
  const list = $("workers");
  list.replaceChildren();
  $("workers-count").textContent = snap.workers.length ? `${snap.workers.length}개` : "";
  const empty = $("workers-empty");
  empty.hidden = snap.workers.length > 0;
  empty.textContent = snap.refreshing ? "불러오는 중…" : snap.fetched_at ? "배포된 Worker가 없습니다" : "토큰을 설정하면 여기에 표시됩니다";

  for (const w of snap.workers) {
    const m = w.metrics;
    const open = openWorkers.has(w.name);
    const item = h("div", { class: `worker${open ? " open" : ""}` });
    const sub = [
      w.domains.length ? w.domains[0] + (w.domains.length > 1 ? ` 외 ${w.domains.length - 1}` : "") : null,
      w.handlers.length ? w.handlers.join(", ") : null,
      `배포 ${relTime(w.modified_on)}`,
    ].filter(Boolean).join(" · ");
    const row = h("div", { class: "worker-row", role: "button", tabindex: "0" },
      h("div", { class: "worker-name" },
        h("strong", { class: `h-${w.health}`, title: w.name }, w.name),
        h("span", { class: "sub", title: fullTime(w.modified_on) }, sub),
      ),
      m ? sparkline(m.hourly_requests) : h("span", { class: "muted small" }, "분석 없음"),
      h("div", { class: "stat" }, h("b", {}, m ? compact(m.requests) : "–"), h("span", {}, "요청")),
      h("div", { class: `stat${m && m.errors && m.error_rate_pct >= snap.threshold_pct ? " bad" : ""}` },
        h("b", {}, m ? pct(m.error_rate_pct) : "–"), h("span", {}, m ? `오류 ${num(m.errors)}` : "오류율")),
      h("div", { class: "stat hide-sm" }, h("b", {}, m ? ms(m.cpu_p50_ms) : "–"), h("span", {}, "CPU p50")),
      h("span", { class: "chev" }, "›"),
    );
    const toggle = () => {
      if (openWorkers.has(w.name)) openWorkers.delete(w.name);
      else openWorkers.add(w.name);
      renderWorkers(snapshot);
    };
    row.addEventListener("click", toggle);
    row.addEventListener("keydown", (e) => (e.key === "Enter" || e.key === " ") && (e.preventDefault(), toggle()));
    item.append(row);
    if (open) item.append(renderDetail(w, snap));
    list.append(item);
  }
}

function panel(title, ...body) {
  return h("div", { class: "panel" }, h("h3", {}, title), ...body);
}
const line = (k, v, title) => h("div", { class: "kv-line small" }, h("span", { class: "muted" }, k), h("span", { title }, v));

function sectionBody(section, fn) {
  if (!section) return h("p", { class: "muted small" }, "불러오는 중…");
  if (section.error) return h("p", { class: "small h-warning" }, section.error);
  return fn(section.data);
}

function renderDetail(w, snap) {
  const m = w.metrics;
  const box = h("div", { class: "detail" });

  box.append(panel("최근 24시간",
    line("요청", m ? num(m.requests) : "–"),
    line("오류", m ? `${num(m.errors)} (${pct(m.error_rate_pct)})` : "–"),
    line("서브요청", m ? num(m.subrequests) : "–"),
    line("CPU 시간 p50 / p99", m ? `${ms(m.cpu_p50_ms)} / ${ms(m.cpu_p99_ms)}` : "–"),
    line("오늘(UTC) 요청", m ? num(m.today_requests) : "–"),
  ));

  box.append(panel("실패 유형",
    !m ? h("p", { class: "muted small" }, "분석 데이터 없음")
      : m.failures.length === 0 ? h("p", { class: "muted small" }, "실패한 요청이 없습니다")
      : h("ul", {}, m.failures.map((f) => h("li", { class: "small" }, h("span", {}, STATUS_LABEL[f.status] || f.status), h("b", {}, num(f.requests))))),
  ));

  const d = detailCache.get(w.name);
  const sub = snap.workers_dev_subdomain.data;
  box.append(panel("스크립트",
    line("호환성 날짜", w.compatibility_date || "–"),
    line("사용 모델", w.usage_model || "–"),
    line("마지막 배포", w.modified_on ? `${relTime(w.modified_on)}${w.last_deployed_from ? ` · ${w.last_deployed_from}` : ""}` : "–", fullTime(w.modified_on)),
    line("생성", w.created_on ? new Date(w.created_on).toLocaleDateString("ko-KR") : "–"),
    w.has_assets ? line("정적 자산", "있음") : null,
    d && d.settings.data && d.settings.data.compatibility_flags.length
      ? line("호환성 플래그", d.settings.data.compatibility_flags.join(", ")) : null,
    d && d.settings.data ? line("관측성(로그)", d.settings.data.observability ? "켜짐" : "꺼짐") : null,
  ));

  const routes = [];
  for (const host of w.domains) routes.push(h("li", { class: "small" }, h("button", { class: "link", onclick: () => openLink({ kind: "host", host }) }, host), h("span", { class: "tag" }, "커스텀 도메인")));
  const wd = d && d.subdomain.data;
  if (wd && wd.enabled && sub) {
    const host = `${w.name}.${sub}.workers.dev`;
    routes.push(h("li", { class: "small" }, h("button", { class: "link", onclick: () => openLink({ kind: "host", host }) }, host), h("span", { class: "tag" }, "workers.dev")));
  }
  box.append(panel("주소",
    routes.length ? h("ul", {}, routes) : null,
    !d ? h("p", { class: "muted small" }, "불러오는 중…")
      : d.subdomain.error ? h("p", { class: "small h-warning" }, d.subdomain.error)
      : !routes.length ? h("p", { class: "muted small" }, "공개 주소 없음(라우트는 영역 설정에서 확인)") : null,
    snap.custom_domains_error ? h("p", { class: "small h-warning" }, snap.custom_domains_error) : null,
  ));

  box.append(panel("바인딩", sectionBody(d && d.settings, (st) =>
    st.bindings.length === 0 ? h("p", { class: "muted small" }, "바인딩 없음")
      : h("ul", {}, st.bindings.map((b) => h("li", { class: "small" },
        h("span", { title: b.target || "" }, b.name, b.target ? h("span", { class: "muted" }, ` → ${b.target}`) : null),
        h("span", { class: "tag" }, BINDING_LABEL[b.kind] || b.kind)))),
  )));

  box.append(panel("크론 트리거", sectionBody(d && d.schedules, (list) =>
    list.length === 0 ? h("p", { class: "muted small" }, "없음")
      : h("ul", {}, list.map((c) => h("li", { class: "small" }, h("span", { class: "mono" }, c.cron)))),
  )));

  const depPanel = panel("배포 이력", sectionBody(d && d.deployments, (list) =>
    list.length === 0 ? h("p", { class: "muted small" }, "기록 없음")
      : h("ul", {}, list.slice(0, 6).map((dep) => h("li", { class: "small" },
        h("span", { title: [fullTime(dep.created_on), dep.author_email, dep.message].filter(Boolean).join("\n") },
          relTime(dep.created_on),
          dep.message ? h("span", { class: "muted" }, ` · ${dep.message}`) : null),
        h("span", { class: "tag" }, [dep.source, dep.versions.length > 1 ? `분할 ${dep.versions.map((v) => `${Math.round(v.percentage)}%`).join("/")}` : null].filter(Boolean).join(" · ") || "배포")))),
  ));
  box.append(depPanel);

  box.append(h("div", { class: "detail-actions" },
    h("button", { class: "ghost", onclick: () => openLink({ kind: "worker", name: w.name }) }, "Cloudflare에서 열기 ↗"),
    h("button", { class: "ghost", onclick: () => { detailCache.delete(w.name); loadDetail(w.name); renderWorkers(snapshot); } }, "상세 다시 불러오기"),
  ));

  if (!d) loadDetail(w.name);
  return box;
}

const loading = new Set();
async function loadDetail(name) {
  if (loading.has(name)) return;
  loading.add(name);
  try {
    detailCache.set(name, await invoke("worker_detail", { name }));
  } catch (e) {
    const err = { data: null, error: String(e) };
    detailCache.set(name, { settings: err, subdomain: err, schedules: err, deployments: err });
  } finally {
    loading.delete(name);
  }
  if (snapshot && openWorkers.has(name)) renderWorkers(snapshot);
}

function renderKv(snap) {
  const box = $("kv");
  box.replaceChildren();
  const kv = snap.kv;
  $("kv-count").textContent = kv.data ? `${kv.data.length}개` : "";
  if (kv.error) box.append(h("p", { class: "small muted" }, kv.error));
  else if (!kv.data) box.append(h("p", { class: "small muted" }, snap.refreshing ? "불러오는 중…" : "–"));
  else if (kv.data.length === 0) box.append(h("p", { class: "small muted" }, "KV 네임스페이스가 없습니다"));
  else for (const n of kv.data) box.append(h("div", { class: "chip" }, h("b", {}, n.title), h("span", { class: "mono" }, n.id)));
}

// ------------------------------------------------------------------ 설정

function openSettings() {
  $("settings").classList.add("open");
  $("settings").setAttribute("aria-hidden", "false");
  $("scrim").hidden = false;
  // 설정이 열려 있는 동안 뒤쪽 대시보드는 스크롤되지 않게 한다.
  document.documentElement.classList.add("drawer-open");
  loadSettings();
}
function closeSettings() {
  $("settings").classList.remove("open");
  $("settings").setAttribute("aria-hidden", "true");
  $("scrim").hidden = true;
  document.documentElement.classList.remove("drawer-open");
}

function settingsMsg(text, kind = "") {
  const el = $("settings-msg");
  el.textContent = text;
  el.className = `small ${kind}`;
}

function fillSettings(view) {
  const st = $("token-state");
  if (view.token_error) {
    st.textContent = `자격 증명 관리자 오류: ${view.token_error}`;
    st.className = "small none";
  } else {
    st.textContent = view.has_token ? "✓ 토큰이 저장되어 있습니다" : "저장된 토큰이 없습니다";
    st.className = `small ${view.has_token ? "ok" : "none"}`;
  }
  $("delete-token").disabled = !view.has_token;
  $("account-id").value = view.settings.account_id;
  $("refresh-minutes").value = view.settings.refresh_minutes;
  $("threshold").value = view.settings.error_rate_threshold_pct;
  $("daily-limit").value = view.settings.daily_request_limit;
  $("autostart").checked = view.autostart;
  if (view.autostart_error) settingsMsg(`자동 실행 상태 확인 실패: ${view.autostart_error}`, "err");
}

async function loadSettings() {
  try {
    fillSettings(await invoke("get_settings"));
  } catch (e) {
    settingsMsg(String(e), "err");
  }
}

$("token-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const input = $("token");
  const token = input.value.trim();
  if (!token) return settingsMsg("토큰을 붙여넣으세요", "err");
  try {
    fillSettings(await invoke("save_token", { token }));
    input.value = "";
    detailCache.clear();
    settingsMsg("토큰을 저장했습니다. 새로고침합니다…", "ok");
  } catch (err) {
    settingsMsg(String(err), "err");
  }
});

$("delete-token").addEventListener("click", async () => {
  if (!confirm("저장된 API 토큰을 자격 증명 관리자에서 삭제할까요?")) return;
  try {
    fillSettings(await invoke("delete_token"));
    detailCache.clear();
    settingsMsg("토큰을 삭제했습니다", "ok");
  } catch (err) {
    settingsMsg(String(err), "err");
  }
});

$("settings-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const settings = {
    account_id: $("account-id").value.trim(),
    refresh_minutes: Number($("refresh-minutes").value),
    error_rate_threshold_pct: Number($("threshold").value),
    daily_request_limit: Number($("daily-limit").value),
  };
  try {
    fillSettings(await invoke("save_settings", { settings }));
    detailCache.clear();
    settingsMsg("설정을 저장했습니다", "ok");
  } catch (err) {
    settingsMsg(String(err), "err");
  }
});

$("autostart").addEventListener("change", async (e) => {
  try {
    fillSettings(await invoke("set_autostart", { enabled: e.target.checked }));
    settingsMsg(e.target.checked ? "Windows 시작 시 자동 실행을 켰습니다" : "자동 실행을 껐습니다", "ok");
  } catch (err) {
    e.target.checked = !e.target.checked;
    settingsMsg(String(err), "err");
  }
});

$("open-settings").addEventListener("click", openSettings);
$("close-settings").addEventListener("click", closeSettings);
$("scrim").addEventListener("click", closeSettings);
document.addEventListener("keydown", (e) => e.key === "Escape" && closeSettings());
$("open-token-page").addEventListener("click", () => openLink({ kind: "token_page" }));
$("open-dash").addEventListener("click", () => openLink({ kind: "dashboard" }));
$("refresh").addEventListener("click", () => {
  detailCache.clear();
  invoke("refresh_now").catch((e) => toast(String(e)));
});

// 상대 시간 표기를 1분마다 갱신
setInterval(() => snapshot && !snapshot.refreshing && render(snapshot), 60_000);

listen("snapshot", (e) => {
  const prevFetched = snapshot && snapshot.fetched_at;
  render(e.payload);
  if (!e.payload.refreshing && e.payload.fetched_at !== prevFetched) {
    // 새 데이터가 오면 펼친 항목의 상세도 다시 받는다.
    for (const name of openWorkers) {
      detailCache.delete(name);
      loadDetail(name);
    }
  }
});
invoke("get_snapshot").then((snap) => {
  render(snap);
  if (snap.health === "unconfigured" && !snap.refreshing) openSettings();
});
