# Cloudflare Workers Tray

Windows 트레이에 상주하면서 내 Cloudflare 계정의 Workers 상태를 보여 주는 가벼운 데스크톱 앱입니다.
웹 대시보드에서 보던 주요 정보를 한 창에 정리해 보여 줍니다.

- **트레이 아이콘 색**으로 전체 상태 요약: 초록(정상) · 주황(경고) · 빨강(오류) · 회색(설정 필요)
- 툴팁·트레이 메뉴 첫 줄에 한 줄 요약, 메뉴에 **지금 새로고침 / 대시보드 열기 / 종료**
- 아이콘을 왼쪽 클릭하면 대시보드 창이 열립니다. 창을 닫아도 앱은 트레이에 남습니다.
- 주기적 새로고침(기본 5분, 설정에서 1~1440분)

## 대시보드에 보이는 것

| 영역 | 내용 | 출처 |
| --- | --- | --- |
| 요약 카드 | 24시간 요청·서브요청, 오류율, 오늘(UTC) 요청과 일일 한도 대비 사용률, Workers 수, workers.dev 서브도메인 | GraphQL `workersInvocationsAdaptive`, REST |
| 시간대별 요청 | 최근 24시간 1시간 단위 요청/오류 막대 그래프 | GraphQL |
| 스크립트 목록 | 이름, 상태 점, 핸들러, 커스텀 도메인, 마지막 배포, 24시간 추이 스파크라인, 요청·오류율·CPU p50 | REST `workers/scripts` + GraphQL |
| 스크립트 상세(펼치기) | CPU p50/p99, 실패 유형(예외·리소스 초과 등), 호환성 날짜·플래그, 관측성, 주소(커스텀 도메인·workers.dev), 바인딩(KV·R2·D1·서비스 등 — 비밀 값은 표시하지 않음), 크론 트리거, 배포 이력(버전 분할 포함) | REST `settings`·`subdomain`·`schedules`·`deployments` |
| KV 네임스페이스 | 제목과 ID | REST `storage/kv/namespaces`(선택 권한) |

**상태 판단**
- 스크립트 하나라도 24시간 오류율이 경고 기준(기본 5%) 이상이면 경고
- 오늘(UTC) 요청이 일일 한도(기본 100,000 = 무료 플랜)의 80% 이상이면 경고, 100%면 오류
- 목록·분석 조회 실패(네트워크·토큰 오류 포함)는 오류로 표시하고 원인을 창 상단에 그대로 보여 줍니다
- KV·커스텀 도메인처럼 선택 정보의 권한이 없으면 해당 칸에만 안내하고 전체 상태는 바꾸지 않습니다

## API 토큰 준비 (사용자가 직접)

이 앱은 Wrangler의 OAuth 로그인 정보를 쓰지 않습니다. 읽기 전용 API 토큰을 따로 만들어 앱에 넣습니다.

1. <https://dash.cloudflare.com/profile/api-tokens> → **토큰 생성** → **사용자 지정 토큰 만들기**
2. 권한
   - 계정 › **Workers 스크립트** › 읽기 (Account › Workers Scripts › Read)
   - 계정 › **계정 분석** › 읽기 (Account › Account Analytics › Read)
   - (선택) 계정 › **Workers KV 저장소** › 읽기 — KV 목록을 보려면
3. 계정 리소스: 대상 계정만 포함
4. 생성된 토큰 값을 앱의 **설정 › API 토큰**에 붙여넣고 저장

토큰은 **Windows 자격 증명 관리자**(대상 이름 `api-token.cloudflare-workers-tray`)에만 저장됩니다.
설정 파일·로그·화면에는 다시 나타나지 않으며, 설정에서 삭제할 수 있습니다.
계정 ID는 비워 두면 토큰으로 접근 가능한 계정이 하나일 때 자동으로 채웁니다.

## 빌드 · 실행

필요: Rust(stable, MSVC), Node.js(Tauri CLI용), WebView2 런타임(Windows 11 기본 포함)

```powershell
npm install
npm run build        # = tauri build --no-bundle → src-tauri\target\release\cloudflare-workers-tray.exe
npm run dev          # 개발 실행
cd src-tauri; cargo test   # 단위 테스트
```

설치 프로그램(NSIS)이 필요하면 `npx tauri build`(번들 포함)를 씁니다.

- 설정 파일: `%APPDATA%\com.jeiel85.cloudflareworkerstray\settings.json`
- Windows 시작 시 자동 실행: 설정의 스위치로 켭니다(기본 꺼짐). 현재 실행 파일 경로가 등록되므로 exe를 옮기면 다시 켜야 합니다.
- 앱은 하나만 실행됩니다. 이미 실행 중일 때 다시 실행하면 기존 창이 열립니다.

## 아키텍처

**패턴: 계층형 MVC 변형** — 트레이 상주 앱 하나 규모라 MVC로 충분합니다. 화면이 하나뿐이고 상태가
"주기적으로 새로 만든 스냅숏 하나"라서 MVVM 바인딩이나 Clean Architecture의 포트·어댑터 계층은
얻는 것보다 비용이 큽니다. 대신 **I/O와 판단 로직을 분리**해, 판단 로직(파싱·집계)은 네트워크·Tauri 없이 단위 테스트합니다.

```
ui/ (View)          ── IPC invoke / "snapshot" 이벤트 ──  src-tauri/src/lib.rs (Controller)
tray.rs (View)      ◀─ 상태 반영 ───────────────────────┘     │
                                                              ├─ cloudflare/ (데이터 접근)
                                                              ├─ status.rs   (Model: 집계·판단)
                                                              └─ settings.rs (설정·토큰 저장)
```

| 모듈 | 책임 |
| --- | --- |
| `src-tauri/src/cloudflare/mod.rs` | Cloudflare REST v4·GraphQL HTTP 호출만 담당. 토큰을 들고 있어 `Debug`를 구현하지 않음 |
| `src-tauri/src/cloudflare/model.rs` | 응답 타입과 `(HTTP 상태, 본문) → 결과` 순수 파서. 인증 오류/API 오류/GraphQL 오류 분류 |
| `src-tauri/src/status.rs` | 원자료를 화면용 `Snapshot`으로 집계(스크립트별 지표, 24시간 버킷, 상태 판정, 요약 문구·툴팁) |
| `src-tauri/src/settings.rs` | 설정 JSON 읽기/검증/원자적 저장, API 토큰의 자격 증명 관리자 저장·삭제 |
| `src-tauri/src/tray.rs` | 트레이 아이콘(상태 색을 코드로 그림)·메뉴·툴팁 |
| `src-tauri/src/lib.rs` | 앱 조립: 공유 상태, 새로고침 루프(주기 + 수동 깨우기), IPC 명령, 창 닫기→숨기기, 링크 열기(정해진 형태만) |
| `ui/` | 프레임워크 없는 HTML/CSS/JS 대시보드. 받은 스냅숏을 그리기만 하고 판단하지 않음. 라이트/다크 자동 |

데이터 흐름: 새로고침 루프가 `cloudflare`로 5개 요청(스크립트 목록·분석·커스텀 도메인·KV·서브도메인)을
동시에 보내고 → `status::build_snapshot`이 집계 → `lib.rs`가 트레이와 창에 같은 스냅숏을 전달합니다.
스크립트 상세는 펼칠 때만 4개 요청을 보내 평소 호출량을 줄입니다.

## 라이선스

[MIT](LICENSE)
