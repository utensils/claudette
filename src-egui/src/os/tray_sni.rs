//! The Linux tray: the same [`TrayModel`] as the macOS one, shown as a
//! StatusNotifierItem over D-Bus (`ksni`, pure Rust: no GTK, no
//! libappindicator). With no tray host running it stays quiet and appears
//! if one starts later.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use super::tray::TrayItem;

/// One row of the exported menu.
#[derive(Debug, Clone, PartialEq)]
pub enum Row {
    Item {
        /// `None`: a repository header, shown disabled.
        id: Option<String>,
        label: String,
    },
    Separator,
}

/// In a DBusMenu label a single underscore marks the access key.
fn escape(label: &str) -> String {
    label.replace('_', "__")
}

pub fn rows(items: &[TrayItem]) -> Vec<Row> {
    items
        .iter()
        .map(|item| match item {
            TrayItem::Header { label } => Row::Item {
                id: None,
                label: escape(label),
            },
            TrayItem::Workspace { id, label, .. } => Row::Item {
                id: Some(id.clone()),
                label: escape(label),
            },
            TrayItem::Action { id, label } => Row::Item {
                id: Some((*id).to_owned()),
                label: escape(label),
            },
            TrayItem::Separator => Row::Separator,
        })
        .collect()
}

/// Straight RGBA to the protocol's ARGB32 in network byte order.
pub fn argb(mut pixels: Vec<u8>) -> Vec<u8> {
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.rotate_right(1);
    }
    pixels
}

#[cfg(target_os = "linux")]
pub use native::NativeTray;

#[cfg(target_os = "linux")]
mod native {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use ksni::menu::{MenuItem, StandardItem};
    use ksni::{Icon, ToolTip, TrayMethods};
    use tokio::sync::watch;

    use super::super::tray::{TrayModel, decode_rgba};
    use super::{Row, argb, rows};

    /// A clicked row's id, handed to the UI thread.
    pub type Click = Arc<dyn Fn(String) + Send + Sync>;

    struct Item {
        model: TrayModel,
        click: Click,
        online: Arc<AtomicBool>,
    }

    impl ksni::Tray for Item {
        // As on macOS, a left click opens the menu.
        const MENU_ON_ACTIVATE: bool = true;

        fn id(&self) -> String {
            "claudette".into()
        }

        fn title(&self) -> String {
            "Claudette".into()
        }

        fn icon_pixmap(&self) -> Vec<Icon> {
            let Ok((rgba, width, height)) = decode_rgba(self.model.style.icon().0) else {
                return Vec::new();
            };
            vec![Icon {
                width: width as i32,
                height: height as i32,
                data: argb(rgba),
            }]
        }

        fn tool_tip(&self) -> ToolTip {
            ToolTip {
                title: self.model.tooltip.clone(),
                ..Default::default()
            }
        }

        fn menu(&self) -> Vec<MenuItem<Self>> {
            rows(&self.model.items)
                .into_iter()
                .map(|row| match row {
                    Row::Separator => MenuItem::Separator,
                    Row::Item { id, label } => StandardItem {
                        label,
                        enabled: id.is_some(),
                        activate: Box::new(move |item: &mut Self| {
                            if let Some(id) = &id {
                                (item.click)(id.clone());
                            }
                        }),
                        ..Default::default()
                    }
                    .into(),
                })
                .collect()
        }

        fn watcher_online(&self) {
            self.online.store(true, Ordering::Relaxed);
        }

        fn watcher_offline(&self, _: ksni::OfflineReason) -> bool {
            self.online.store(false, Ordering::Relaxed);
            true
        }
    }

    pub struct NativeTray {
        /// Dropping it takes the icon down.
        models: watch::Sender<TrayModel>,
        online: Arc<AtomicBool>,
    }

    impl NativeTray {
        pub fn new(model: &TrayModel, runtime: &tokio::runtime::Handle, click: Click) -> Self {
            let (models, mut changes) = watch::channel(model.clone());
            let online = Arc::new(AtomicBool::new(false));
            let registered = online.clone();
            runtime.spawn(async move {
                // Assumed until `watcher_offline` says otherwise.
                registered.store(true, Ordering::Relaxed);
                let item = Item {
                    model: changes.borrow_and_update().clone(),
                    click,
                    online: registered.clone(),
                };
                let handle = match item.assume_sni_available(true).spawn().await {
                    Ok(handle) => handle,
                    Err(e) => {
                        registered.store(false, Ordering::Relaxed);
                        tracing::debug!(target: "claudette::egui", error = %e, "system tray unavailable");
                        return;
                    }
                };
                while changes.changed().await.is_ok() {
                    let next = changes.borrow_and_update().clone();
                    if handle.update(|item| item.model = next).await.is_none() {
                        break;
                    }
                }
                handle.shutdown().await;
                registered.store(false, Ordering::Relaxed);
            });
            Self { models, online }
        }

        pub fn update(&mut self, model: &TrayModel) {
            self.models.send_if_modified(|shown| {
                let changed = shown != model;
                if changed {
                    shown.clone_from(model);
                }
                changed
            });
        }

        /// Whether a tray host is showing the icon.
        pub fn online(&self) -> bool {
            self.online.load(Ordering::Relaxed)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_disable_headers_and_keep_underscores_visible() {
        let items = [
            TrayItem::Header {
                label: "my_repo".into(),
            },
            TrayItem::Workspace {
                id: "tray:ws:a".into(),
                label: "fix_bug".into(),
                state: crate::ui::agent_status::AgentState::Idle,
            },
            TrayItem::Separator,
            TrayItem::Action {
                id: "tray:quit",
                label: "Quit".into(),
            },
        ];
        let item = |id: Option<&str>, label: &str| Row::Item {
            id: id.map(str::to_owned),
            label: label.into(),
        };
        assert_eq!(
            rows(&items),
            [
                item(None, "my__repo"),
                item(Some("tray:ws:a"), "fix__bug"),
                Row::Separator,
                item(Some("tray:quit"), "Quit"),
            ]
        );
    }

    #[test]
    fn pixels_become_argb() {
        assert_eq!(argb(vec![1, 2, 3, 4, 5, 6, 7, 8]), [4, 1, 2, 3, 8, 5, 6, 7]);
    }
}
