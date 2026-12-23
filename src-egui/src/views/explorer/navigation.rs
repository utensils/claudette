use super::TreeRow;
use crate::keymap::Keymap;
use egui::{Id, Key, Ui};

#[derive(PartialEq, Debug)]
pub(super) enum Nav {
    Select(usize),
    Activate(usize),
    Rename(usize),
    Trash(usize),
    Undo,
}

pub(super) fn get(
    ui: &Ui,
    tree: Id,
    map: &Keymap,
    rows: &[TreeRow<'_>],
    selected: Option<&str>,
) -> Option<Nav> {
    if !ui.memory(|m| m.has_focus(tree) && m.top_modal_layer().is_none())
        || egui::Popup::is_any_open(ui.ctx())
    {
        return None;
    }
    ui.memory_mut(|m| {
        m.set_focus_lock_filter(
            tree,
            egui::EventFilter {
                horizontal_arrows: true,
                vertical_arrows: true,
                ..Default::default()
            },
        )
    });
    let undo = map
        .effective_of("file-viewer.undo-file-operation")
        .and_then(crate::keymap::parse);
    let key = ui.input_mut(|i| {
        let index = i.events.iter().position(|e| match e {
            egui::Event::Key {
                key,
                physical_key,
                modifiers,
                pressed: true,
                repeat,
                ..
            } => {
                (!repeat
                    && undo.as_ref().is_some_and(|a| {
                        a.matches(*key, *physical_key, *modifiers, cfg!(target_os = "macos"))
                    }))
                    || modifiers.is_none()
                        && matches!(
                            key,
                            Key::ArrowUp
                                | Key::ArrowDown
                                | Key::ArrowLeft
                                | Key::ArrowRight
                                | Key::Home
                                | Key::End
                                | Key::Enter
                                | Key::Space
                                | Key::F2
                                | Key::Delete
                        )
            }
            _ => false,
        })?;
        if let egui::Event::Key {
            key,
            physical_key,
            modifiers,
            ..
        } = i.events.remove(index)
        {
            Some((
                key,
                undo.is_some_and(|a| {
                    a.matches(key, physical_key, modifiers, cfg!(target_os = "macos"))
                }),
            ))
        } else {
            None
        }
    })?;
    if key.1 {
        return Some(Nav::Undo);
    }
    navigate(rows, selected, key.0)
}

fn navigate(rows: &[TreeRow<'_>], selected: Option<&str>, key: Key) -> Option<Nav> {
    if rows.is_empty() {
        return None;
    }
    let current = rows.iter().position(|r| Some(r.path) == selected);
    let last = rows.len() - 1;
    Some(match key {
        Key::Home => Nav::Select(0),
        Key::End => Nav::Select(last),
        Key::ArrowDown => Nav::Select(current.map_or(0, |i| (i + 1).min(last))),
        Key::ArrowUp => Nav::Select(current.unwrap_or(0).saturating_sub(1)),
        Key::ArrowRight => {
            let i = current?;
            if !rows[i].dir? {
                Nav::Activate(i)
            } else if rows.get(i + 1).is_some_and(|r| r.depth > rows[i].depth) {
                Nav::Select(i + 1)
            } else {
                return None;
            }
        }
        Key::ArrowLeft => {
            let i = current?;
            if rows[i].dir == Some(true) {
                Nav::Activate(i)
            } else {
                Nav::Select((0..i).rev().find(|&j| rows[j].depth < rows[i].depth)?)
            }
        }
        Key::Enter | Key::Space => Nav::Activate(current?),
        Key::F2 => Nav::Rename(current?),
        Key::Delete => Nav::Trash(current?),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tree_traverses_nested_directories_and_handles_the_first_and_last_row() {
        let rows = [
            TreeRow {
                depth: 0,
                path: "a",
                name: "a",
                dir: Some(true),
            },
            TreeRow {
                depth: 1,
                path: "a/b",
                name: "b",
                dir: Some(true),
            },
            TreeRow {
                depth: 2,
                path: "a/b/c",
                name: "c",
                dir: None,
            },
            TreeRow {
                depth: 0,
                path: "d",
                name: "d",
                dir: Some(false),
            },
        ];
        assert_eq!(navigate(&rows, None, Key::ArrowDown), Some(Nav::Select(0)));
        assert_eq!(
            navigate(&rows, Some("a/b/c"), Key::ArrowLeft),
            Some(Nav::Select(1))
        );
        assert_eq!(
            navigate(&rows, Some("a"), Key::ArrowRight),
            Some(Nav::Select(1))
        );
        assert_eq!(
            navigate(&rows, Some("a/b"), Key::ArrowLeft),
            Some(Nav::Activate(1))
        );
        assert_eq!(
            navigate(&rows, Some("d"), Key::ArrowRight),
            Some(Nav::Activate(3))
        );
        assert_eq!(
            navigate(&rows, Some("d"), Key::ArrowDown),
            Some(Nav::Select(3))
        );
        assert_eq!(
            navigate(&rows, Some("a/b/c"), Key::Enter),
            Some(Nav::Activate(2))
        );
    }
}
