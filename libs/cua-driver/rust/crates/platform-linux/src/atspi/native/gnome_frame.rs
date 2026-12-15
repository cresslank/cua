// SPDX-License-Identifier: MIT

use super::{accessible_for, call, AccessibilityConnection, CoordType, ProxyExt, RawObjectRef};
use crate::wayland::shell_helper::{trusted_windows_for_pid, ShellWindow};

struct TopLevel {
    role: String,
    title: String,
    width: i32,
    height: i32,
}

fn frame_role(role: &str) -> bool {
    matches!(
        role,
        "frame" | "window" | "dialog" | "alert" | "file chooser"
    )
}

pub(super) async fn resolve(
    conn: &AccessibilityConnection,
    seeds: &[RawObjectRef],
    pid: u32,
    xid: u64,
) -> Option<usize> {
    let windows = super::bounded_blocking(move || trusted_windows_for_pid(pid)).await??;
    let mut roots = Vec::with_capacity(seeds.len());
    for seed in seeds {
        let acc = call(accessible_for(conn, seed)).await?.ok()?;
        let role = call(acc.get_role_name()).await?.ok()?;
        let (title, width, height) = if frame_role(&role) {
            let title = call(acc.name()).await?.ok()?;
            let proxies = call(acc.proxies()).await?.ok()?;
            let component = call(proxies.component()).await?.ok()?;
            let (_, _, width, height) =
                call(component.get_extents(CoordType::Screen)).await?.ok()?;
            (title, width, height)
        } else {
            // Keep seed ordinals without requiring Component on menus and other non-frames.
            (String::new(), 0, 0)
        };
        roots.push(TopLevel {
            role,
            title,
            width,
            height,
        });
    }
    correlate_gnome_frame(&roots, &windows, xid)
}

/// Both snapshots belong to the same pid. Wayland frame origins can be fictitious,
/// and neither stacking nor AT-SPI child order proves which sibling renders a window.
fn correlate_gnome_frame(roots: &[TopLevel], windows: &[ShellWindow], xid: u64) -> Option<usize> {
    let mut targets = windows.iter().filter(|w| w.info.xid == xid);
    let target = targets.next()?;
    if targets.next().is_some() || target.info.title.is_empty() {
        return None;
    }
    let matches = |frame: &TopLevel, window: &ShellWindow| {
        let info = &window.info;
        matches!(
            window.window_type.as_deref(),
            None | Some("normal" | "dialog" | "modal_dialog" | "utility")
        ) && frame_role(&frame.role)
            && frame.title == info.title
            && frame.width > 0
            && frame.height > 0
            && info.width > 0
            && info.height > 0
            && (frame.width as u32).abs_diff(info.width) <= 1
            && (frame.height as u32).abs_diff(info.height) <= 1
    };
    let mut candidates = roots
        .iter()
        .enumerate()
        .filter(|(_, frame)| matches(frame, target));
    let (ordinal, frame) = candidates.next()?;
    if candidates.next().is_some() || windows.iter().filter(|w| matches(frame, w)).count() != 1 {
        return None;
    }
    Some(ordinal)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::x11::WindowInfo;

    #[test]
    fn gnome_frame_requires_a_unique_pair_in_both_directions() {
        let window = |xid, title: &str, width, kind: Option<&str>| ShellWindow {
            info: WindowInfo {
                xid,
                pid: Some(42),
                title: title.into(),
                app_name: String::new(),
                is_on_screen: true,
                z_index: None,
                x: 0,
                y: 0,
                width,
                height: 600,
            },
            focused: false,
            window_type: kind.map(str::to_owned),
        };
        let root = |role: &str, title: &str, width, height| TopLevel {
            role: role.into(),
            title: title.into(),
            width,
            height,
        };
        let a = || window(1, "A", 800, Some("normal"));
        let b = || window(2, "B", 800, Some("dialog"));
        let frame = || root("frame", "A", 800, 600);
        let dialog = || root("dialog", "B", 800, 600);
        let twin = || window(2, "A", 800, Some("normal"));
        let other = || root("window", "A", 800, 600);
        let popup = || window(2, "A", 800, Some("popup_menu"));
        let old = |id| window(id, "A", 800, None);
        for (case, windows, roots, xid, expected) in [
            (
                "reordered",
                vec![a(), b()],
                vec![dialog(), frame()],
                1,
                Some(1),
            ),
            (
                "reversed",
                vec![b(), a()],
                vec![frame(), dialog()],
                1,
                Some(0),
            ),
            ("twins", vec![a(), twin()], vec![frame(), other()], 1, None),
            (
                "twins reversed",
                vec![a(), twin()],
                vec![other(), frame()],
                1,
                None,
            ),
            ("extra frame", vec![a()], vec![frame(), other()], 1, None),
            ("missing frame", vec![a(), twin()], vec![frame()], 1, None),
            (
                "different sizes",
                vec![a(), window(2, "A", 900, Some("utility"))],
                vec![root("frame", "A", 900, 600), frame()],
                2,
                Some(0),
            ),
            (
                "popup sibling",
                vec![a(), popup()],
                vec![frame()],
                1,
                Some(0),
            ),
            ("popup target", vec![popup()], vec![frame()], 2, None),
            ("old helper", vec![old(1)], vec![frame()], 1, Some(0)),
            (
                "old helper extra",
                vec![old(1), old(2)],
                vec![frame()],
                1,
                None,
            ),
            ("unknown id", vec![a()], vec![frame()], 2, None),
            (
                "non-frame",
                vec![a()],
                vec![root("menu", "A", 800, 600), frame()],
                1,
                Some(1),
            ),
            ("navigating", vec![a()], vec![dialog()], 1, None),
            (
                "rounding",
                vec![a()],
                vec![root("frame", "A", 799, 601)],
                1,
                Some(0),
            ),
            (
                "too wide",
                vec![a()],
                vec![root("frame", "A", 802, 600)],
                1,
                None,
            ),
            (
                "too short",
                vec![a()],
                vec![root("frame", "A", 800, 598)],
                1,
                None,
            ),
        ] {
            assert_eq!(
                correlate_gnome_frame(&roots, &windows, xid),
                expected,
                "{case}"
            );
        }
    }
}
