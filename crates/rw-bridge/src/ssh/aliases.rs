//! Read ordinary named entries as data. Evaluating Match exec with ssh -G
//! can run a local command, so the full evaluator requires an explicit import.
use super::{AliasRoute, parse_ssh_g};
use std::{
    fs::File,
    io::{ErrorKind, Read},
    path::Path,
};

#[derive(Default)]
struct Config {
    named: bool,
    options: String,
    files: usize,
}

impl Config {
    /// OpenSSH restores the enclosing Host condition after each Include.
    /// Decline the automatic import when a condition or include needs the
    /// full parser. Using just part of such a route could select another PC.
    fn read(&mut self, path: &Path, base: &Path, target: &str) -> Option<()> {
        self.files += 1;
        if self.files > 16 || !path.is_absolute() {
            return None;
        }
        #[cfg(windows)]
        {
            use crate::profile::{SystemFiles, key_reference_eligible};
            key_reference_eligible(&SystemFiles, path.to_str()?).ok()?;
        }
        if path
            .ancestors()
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .any(crate::download::is_reparse)
        {
            return None;
        }
        let metadata = match std::fs::metadata(path) {
            Ok(metadata) => metadata,
            Err(e) if e.kind() == ErrorKind::NotFound => return Some(()),
            Err(_) => return None,
        };
        const LIMIT: u64 = 256 * 1024;
        if !metadata.is_file() || metadata.len() > LIMIT {
            return None;
        }
        let mut text = String::new();
        File::open(path)
            .ok()?
            .take(LIMIT + 1)
            .read_to_string(&mut text)
            .ok()?;
        if text.len() as u64 > LIMIT {
            return None;
        }
        let mut active = true;
        for line in text.trim_start_matches('\u{feff}').lines() {
            // Let OpenSSH handle a hash inside a value. Ordinary comments
            // start at a token boundary and have no bearing on the route.
            let line = match line.split_once('#') {
                Some((before, _)) if before.is_empty() || before.ends_with(char::is_whitespace) => {
                    before
                }
                Some(_) => return None,
                None => line,
            };
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let (key, value) = line.split_once(|c: char| c.is_ascii_whitespace() || c == '=')?;
            let value = value.trim().strip_prefix('=').unwrap_or(value).trim();
            let key = key.to_ascii_lowercase();
            match key.as_str() {
                "host" => {
                    active = false;
                    for host in value.split_ascii_whitespace() {
                        if host == "*" {
                            active = true;
                        } else if host.eq_ignore_ascii_case(target) {
                            active = true;
                            self.named = true;
                        } else if host.contains(['*', '?', '!', '"', '\'']) {
                            return None;
                        }
                    }
                }
                "match" => return None,
                _ if !active => continue,
                "include" => {
                    let value = argument(value)?;
                    let path = if let Some(rest) = value
                        .strip_prefix("~/")
                        .or_else(|| value.strip_prefix("~\\"))
                    {
                        base.parent()?.join(rest)
                    } else {
                        base.join(value)
                    };
                    if value.contains(['*', '?', '$', '%', '[', ']'])
                        || path
                            .components()
                            .any(|p| p == std::path::Component::ParentDir)
                    {
                        return None;
                    }
                    self.read(&path, base, target)?;
                }
                "hostname" | "user" | "port" | "identityfile" | "proxyjump" | "bindaddress"
                | "bindinterface" => {
                    let value = argument(value)?;
                    if value.contains(['%', '$'])
                        || (key == "port" && value.parse::<u16>().ok()? == 0)
                    {
                        return None;
                    }
                    self.options.push_str(&format!("{key} {value}\n"));
                }
                "proxycommand" => {
                    // Only the presence of a proxy matters. Its contents never run.
                    self.options.push_str(&format!("proxycommand {value}\n"));
                }
                "canonicalizehostname" if !value.eq_ignore_ascii_case("no") => return None,
                _ => {}
            }
        }
        Some(())
    }

    fn route(mut self, target: &str) -> Option<AliasRoute> {
        if !self.named {
            return None;
        }
        // As with ssh -G, the target name is the default hostname, and an
        // unqualified entry uses this account's name on the helper.
        self.options.push_str(&format!("hostname {target}\n"));
        if let Ok(user) = std::env::var("USERNAME") {
            self.options.push_str(&format!("user {user}\n"));
        }
        let route = parse_ssh_g(&self.options, "");
        route.hostname.as_ref()?;
        Some(route)
    }
}

fn argument(value: &str) -> Option<&str> {
    let value = if let Some(quoted) = value.strip_prefix('"') {
        quoted.strip_suffix('"')?
    } else if value.bytes().any(|c| c.is_ascii_whitespace()) {
        return None;
    } else {
        value
    };
    (!value.is_empty() && !value.contains(['"', '\''])).then_some(value)
}

pub(crate) fn static_alias(target: &str) -> Option<AliasRoute> {
    let home = std::env::var_os("USERPROFILE")?;
    let base = Path::new(&home).join(".ssh");
    let mut config = Config::default();
    config.read(&base.join("config"), &base, target)?;
    if let Some(data) = std::env::var_os("PROGRAMDATA") {
        let base = Path::new(&data).join("ssh");
        config.read(&base.join("ssh_config"), &base, target)?;
    }
    config.route(target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn static_named_aliases_follow_local_includes_without_evaluating_commands() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config");
        let included = dir.path().join("helper config");
        fs::write(&included, "Host gpu render-box\n HostName=192.168.7.9\n User ada\n IdentityFile \"C:/keys for rendering/helper\"\n").unwrap();
        let read = |text: &str, target: &str| {
            fs::write(&config, text).unwrap();
            let mut settings = Config::default();
            settings.read(&config, dir.path(), target)?;
            settings.route(target)
        };
        let ordinary = "Include \"helper config\"\nHost *\n Port 2222\n";
        let route = read(ordinary, "GPU").unwrap();
        assert_eq!(route.hostname.as_deref(), Some("192.168.7.9"));
        assert_eq!(route.user.as_deref(), Some("ada"));
        assert_eq!(route.port, Some(2222));
        assert_eq!(route.identity_files, ["C:/keys for rendering/helper"]);
        assert!(route.direct);
        assert!(read(ordinary, "unlisted").is_none());
        assert!(
            !read(&format!("{ordinary}ProxyJump relay\n"), "gpu")
                .unwrap()
                .direct
        );
        for advanced in [
            "Match exec \"echo hello\"\n Port 23",
            "Host !gpu *\n User other",
            "Include conf.d/*.conf",
        ] {
            assert!(read(&format!("{ordinary}{advanced}\n"), "gpu").is_none());
        }
        assert!(read("Host other\n Include \"helper config\"\n", "gpu").is_none());
    }
}
