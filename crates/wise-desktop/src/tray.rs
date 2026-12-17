use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};
#[derive(Clone, Default)]
pub struct TrayState {
    pub action: Arc<AtomicU8>,
    pub ready: Arc<std::sync::atomic::AtomicBool>,
}
#[cfg(target_os = "linux")]
pub async fn start(state: TrayState) {
    use ksni::TrayMethods;
    struct Tray(TrayState);
    impl ksni::Tray for Tray {
        fn id(&self) -> String {
            "wise-desktop".into()
        }
        fn title(&self) -> String {
            "Wise".into()
        }
        fn icon_name(&self) -> String {
            "".into()
        }
        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            let rgba = icon_rgba();
            let mut argb = Vec::with_capacity(rgba.len());
            for pixel in rgba.chunks_exact(4) {
                argb.extend_from_slice(&[pixel[3], pixel[0], pixel[1], pixel[2]]);
            }
            vec![ksni::Icon {
                width: 32,
                height: 32,
                data: argb,
            }]
        }
        fn activate(&mut self, _x: i32, _y: i32) {
            self.0.action.store(1, Ordering::SeqCst);
        }
        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            vec![
                ksni::menu::StandardItem {
                    label: "Open Wise".into(),
                    activate: Box::new(|tray: &mut Self| {
                        tray.0.action.store(1, Ordering::SeqCst);
                    }),
                    ..Default::default()
                }
                .into(),
                ksni::menu::StandardItem {
                    label: "Quit Wise".into(),
                    activate: Box::new(|tray: &mut Self| {
                        tray.0.action.store(2, Ordering::SeqCst);
                    }),
                    ..Default::default()
                }
                .into(),
            ]
        }
    }
    match Tray(state.clone()).spawn().await {
        Ok(handle) => {
            state.ready.store(true, Ordering::SeqCst);
            let _handle = handle;
            std::future::pending::<()>().await;
        }
        Err(e) => eprintln!("Wise tray unavailable: {e}"),
    }
}
#[cfg(not(target_os = "linux"))]
pub async fn start(_state: TrayState) {}

#[cfg(any(target_os = "windows", target_os = "macos"))]
pub struct NativeTray {
    _icon: tray_icon::TrayIcon,
    open: tray_icon::menu::MenuId,
    quit: tray_icon::menu::MenuId,
}
#[cfg(any(target_os = "windows", target_os = "macos"))]
impl NativeTray {
    pub fn new(state: &TrayState) -> Result<Self, Box<dyn std::error::Error>> {
        use tray_icon::{
            Icon, TrayIconBuilder,
            menu::{Menu, MenuItem},
        };
        let menu = Menu::new();
        let open = MenuItem::new("Open Wise", true, None);
        let quit = MenuItem::new("Quit Wise", true, None);
        menu.append_items(&[&open, &quit])?;
        let icon = Icon::from_rgba(icon_rgba(), 32, 32)?;
        let tray = TrayIconBuilder::new()
            .with_tooltip("Wise")
            .with_icon(icon)
            .with_menu(Box::new(menu))
            .build()?;
        state.ready.store(true, Ordering::SeqCst);
        Ok(Self {
            _icon: tray,
            open: open.id().clone(),
            quit: quit.id().clone(),
        })
    }
    pub fn poll(&self, state: &TrayState) {
        while let Ok(event) = tray_icon::menu::MenuEvent::receiver().try_recv() {
            if event.id == self.open {
                state.action.store(1, Ordering::SeqCst);
            } else if event.id == self.quit {
                state.action.store(2, Ordering::SeqCst);
            }
        }
        while let Ok(event) = tray_icon::TrayIconEvent::receiver().try_recv() {
            if matches!(event, tray_icon::TrayIconEvent::Click { .. }) {
                state.action.store(1, Ordering::SeqCst);
            }
        }
    }
}
fn icon_rgba() -> Vec<u8> {
    crate::app_icon::app_icon_rgba(32)
}
