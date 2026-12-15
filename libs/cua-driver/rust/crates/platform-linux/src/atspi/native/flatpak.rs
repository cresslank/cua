// SPDX-License-Identifier: MIT

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum PidMatch {
    Proxy,
    Exact,
}

fn instance_id(info: &str) -> Option<&str> {
    let mut in_instance = false;
    let mut id = None;
    for line in info.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(section) = line.strip_prefix('[') {
            in_instance = section.strip_suffix(']')? == "Instance";
            continue;
        }
        let (key, value) = line.split_once('=')?;
        if in_instance && key.trim() == "instance-id" {
            let value = value.trim();
            if value.is_empty() || id.is_some() {
                return None;
            }
            id = Some(value);
        }
    }
    id
}

/// Flatpak's accessibility bus connection belongs to its proxy, not the
/// compositor's window owner. Cache the target instance for this scan only.
pub(super) fn matcher(
    target: u32,
    read: impl Fn(u32, &str) -> Option<String>,
) -> impl Fn(u32) -> Option<PidMatch> {
    let instance =
        read(target, "root/.flatpak-info").and_then(|s| instance_id(&s).map(str::to_owned));
    move |pid| {
        if pid == target {
            return Some(PidMatch::Exact);
        }
        let target_id = instance.as_deref()?;
        if read(pid, "comm")?.trim_end_matches('\n') != "xdg-dbus-proxy" {
            return None;
        }
        let info = read(pid, "root/.flatpak-info")?;
        (instance_id(&info)? == target_id).then_some(PidMatch::Proxy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::atspi::native::ApplicationSelection;

    #[test]
    fn parses_only_a_unique_nonempty_instance_id() {
        for (info, expected) in [
            ("instance-id=1", None),
            ("[Instance]\nother=1", None),
            ("[Instance]\n[Application]\ninstance-id=1", None),
            (" [Instance] \n instance-id = 42 \r\n", Some("42")),
            ("[Instance]\ninstance-id=  ", None),
            ("[Instance]\ninstance-id=1\ninstance-id=2", None),
            ("[Instance]\ninstance-id=1\n[broken", None),
        ] {
            assert_eq!(instance_id(info), expected, "{info:?}");
        }
    }

    fn select(apps: &[(u32, bool)]) -> Result<Option<u32>, usize> {
        let matches_pid = matcher(1, |pid, file| {
            Some(match (pid, file) {
                (1..=4, "root/.flatpak-info") => "[Instance]\ninstance-id=42".into(),
                (5, "root/.flatpak-info") => "[Instance]\ninstance-id=43".into(),
                (4, "comm") => "worker\n".into(),
                (2..=6, "comm") => "xdg-dbus-proxy\n".into(),
                _ => return None,
            })
        });
        let mut selection = ApplicationSelection::new();
        for &(pid, populated) in apps {
            if let Some(identity) = matches_pid(pid) {
                selection.consider_matching(identity, pid, populated);
            }
        }
        selection.into_selected()
    }

    #[test]
    fn populated_exact_pid_wins_in_either_order() {
        assert_eq!(select(&[(1, true), (2, true)]), Ok(Some(1)));
        assert_eq!(select(&[(2, true), (3, true), (1, true)]), Ok(Some(1)));
    }

    #[test]
    fn populated_proxy_beats_empty_but_refuses_ambiguity() {
        assert_eq!(select(&[(1, false), (2, true)]), Ok(Some(2)));
        assert_eq!(select(&[(2, true), (3, true)]), Err(2));
        assert_eq!(select(&[(2, false), (1, false)]), Ok(Some(1)));
    }

    #[test]
    fn rejects_non_proxy_sibling_and_unrelated_or_unreadable_proxies() {
        for pid in [4, 5, 6] {
            assert_eq!(select(&[(pid, true)]), Ok(None), "pid={pid}");
        }
    }
}
