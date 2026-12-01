//! 트레이 아이콘·메뉴. 상태에 맞는 아이콘을 코드로 그려 이미지 파일 없이 바꾼다.

use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Wry};

use crate::status::{self, Health, Snapshot};

const TRAY_ID: &str = "main";
const SIZE: u32 = 32;

/// 상태 색 원형 점 + 어두운 테두리(밝은 작업 표시줄에서도 보이도록).
pub fn status_icon(health: Health) -> Image<'static> {
    let (r, g, b) = match health {
        Health::Ok => (0x22, 0xc5, 0x5e),
        Health::Warning => (0xf5, 0x9e, 0x0b),
        Health::Error => (0xef, 0x44, 0x44),
        Health::Unconfigured => (0x9c, 0xa3, 0xaf),
    };
    let mut rgba = vec![0u8; (SIZE * SIZE * 4) as usize];
    let c = (SIZE as f32 - 1.0) / 2.0;
    let radius = SIZE as f32 / 2.0 - 2.0;
    for y in 0..SIZE {
        for x in 0..SIZE {
            let d = ((x as f32 - c).powi(2) + (y as f32 - c).powi(2)).sqrt();
            let alpha = (radius + 0.5 - d).clamp(0.0, 1.0);
            if alpha <= 0.0 {
                continue;
            }
            let (pr, pg, pb) = if d > radius - 2.5 { (0x1f, 0x29, 0x37) } else { (r, g, b) };
            let i = ((y * SIZE + x) * 4) as usize;
            rgba[i..i + 4].copy_from_slice(&[pr, pg, pb, (alpha * 255.0) as u8]);
        }
    }
    Image::new_owned(rgba, SIZE, SIZE)
}

/// 메뉴 첫 줄(비활성 상태 요약)을 갱신하기 위해 보관한다.
pub struct StatusItem(pub MenuItem<Wry>);

pub fn create(app: &AppHandle) -> tauri::Result<()> {
    let status_item = MenuItem::with_id(app, "status", "불러오는 중…", false, None::<&str>)?;
    let refresh = MenuItem::with_id(app, "refresh", "지금 새로고침", true, None::<&str>)?;
    let open = MenuItem::with_id(app, "open", "대시보드 열기", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "종료", true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &status_item,
            &PredefinedMenuItem::separator(app)?,
            &refresh,
            &open,
            &PredefinedMenuItem::separator(app)?,
            &quit,
        ],
    )?;
    app.manage(StatusItem(status_item));

    TrayIconBuilder::with_id(TRAY_ID)
        .icon(status_icon(Health::Unconfigured))
        .tooltip("Cloudflare Workers\n불러오는 중…")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "refresh" => crate::request_refresh(app),
            "open" => crate::show_dashboard(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                crate::show_dashboard(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}

pub fn update(app: &AppHandle, snapshot: &Snapshot) {
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        if let Err(e) = tray.set_icon(Some(status_icon(snapshot.health))) {
            eprintln!("트레이 아이콘 갱신 실패: {e}");
        }
        if let Err(e) = tray.set_tooltip(Some(status::tooltip(snapshot))) {
            eprintln!("트레이 툴팁 갱신 실패: {e}");
        }
    }
    if let Some(item) = app.try_state::<StatusItem>() {
        let text: String = snapshot.summary.chars().take(80).collect();
        if let Err(e) = item.0.set_text(text) {
            eprintln!("트레이 메뉴 갱신 실패: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_has_transparent_corners_and_colored_center() {
        let img = status_icon(Health::Ok);
        let px = img.rgba();
        assert_eq!(px.len(), (SIZE * SIZE * 4) as usize);
        assert_eq!(px[3], 0, "모서리는 투명");
        let center = ((SIZE / 2 * SIZE + SIZE / 2) * 4) as usize;
        assert_eq!(&px[center..center + 4], &[0x22, 0xc5, 0x5e, 255]);
    }
}
