use super::*;
use std::collections::{BTreeMap, BTreeSet};

pub struct Inputs<'a> {
    pub market: &'a Path,
    pub trusted: bool,
    pub temp: &'a Path,
    pub source: &'a Path,
    pub out: &'a Path,
    pub installer: Option<&'a Path>,
    pub config: &'a Value,
}
fn scanner(name: &str, dir: &Path) -> Command {
    let mut cmd = Command::new(name);
    cmd.current_dir(dir);
    for (k, _) in env::vars_os() {
        let key = k.to_string_lossy().to_ascii_uppercase();
        if ["SYFT_", "GRYPE_", "GITLEAKS_"]
            .iter()
            .any(|p| key.starts_with(p))
        {
            cmd.env_remove(k);
        }
    }
    cmd.env("GRYPE_DB_AUTO_UPDATE", "false")
        .env("GRYPE_CHECK_FOR_APP_UPDATE", "false")
        .env("SYFT_CHECK_FOR_APP_UPDATE", "false");
    if let Some(cache) = env::var_os("GRYPE_DB_CACHE_DIR") {
        cmd.env("GRYPE_DB_CACHE_DIR", cache);
    }
    cmd
}
fn pin(name: &str, version: &str, tmp: &Path) -> Result<String> {
    let bytes = run(scanner(name, tmp).arg("version"))?;
    let text = String::from_utf8(bytes)?;
    let actual = if name == "gitleaks" {
        text.trim()
    } else {
        text.lines()
            .find_map(|l| l.trim().strip_prefix("Version:"))
            .unwrap_or("")
            .trim()
    };
    ensure!(
        actual.trim_start_matches('v') == version,
        "expected {name} {version}, installed version differs"
    );
    Ok(format!("{name} {version}"))
}

// Never ask the extractor to create paths or links. Each bounded stream goes
// into a regular file that this process creates inside an empty scratch tree.
fn member_path(name: &str) -> Result<PathBuf> {
    let mut path = PathBuf::new();
    for s in name.split(['\\', '/']) {
        let stem = s
            .split('.')
            .next()
            .unwrap_or("")
            .trim_end_matches(' ')
            .to_ascii_uppercase();
        let serial_port = stem
            .strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT"))
            .is_some_and(|suffix| {
                matches!(
                    suffix,
                    "0" | "1"
                        | "2"
                        | "3"
                        | "4"
                        | "5"
                        | "6"
                        | "7"
                        | "8"
                        | "9"
                        | "Ã‚Â¹"
                        | "Ã‚Â²"
                        | "Ã‚Â³"
                )
            });
        ensure!(
            !s.is_empty()
                && !s.ends_with([' ', '.'])
                && !s.contains(['<', '>', ':', '"', '|', '?', '*'])
                && !s.chars().any(char::is_control)
                && !matches!(
                    stem.as_str(),
                    "CON" | "NUL" | "PRN" | "AUX" | "CONIN$" | "CONOUT$"
                )
                && !serial_port,
            "unsupported package member name"
        );
        path.push(s);
    }
    Ok(path)
}
// 7-Zip's NSIS handler reports estimates for solid members and can omit the
// generated uninstaller's size entirely. Always bound the decoded stream.
fn copy_member(
    reader: impl Read,
    writer: &mut impl Write,
    declared: Option<u64>,
    remaining: u64,
    solid: bool,
) -> Result<u64> {
    let limit = declared.unwrap_or(remaining);
    ensure!(limit <= remaining, "package inspection limits exceeded");
    let bytes = io::copy(&mut reader.take(limit + 1), writer)?;
    ensure!(
        bytes <= limit && (solid || declared == Some(bytes)),
        "member extraction incomplete"
    );
    ensure!(declared == Some(0) || bytes > 0, "empty installer member");
    Ok(bytes)
}

fn expand(i: &Inputs, dir: &Path) -> Result<String> {
    let installer = i.installer.context("local NSIS installer absent")?;
    let seven = "7z";
    let about = String::from_utf8(run(scanner(seven, i.temp).arg("i"))?)?;
    ensure!(
        about
            .lines()
            .any(|l| l.starts_with("7-Zip ") && l.split_whitespace().any(|t| t == "26.03")),
        "expected 7-Zip 26.03"
    );
    let raw = run(scanner(seven, i.temp)
        .args(["l", "-slt", "-sccUTF-8", "--"])
        .arg(installer))?;
    let listing = String::from_utf8(raw)?.replace("\r\n", "\n");
    let (header, entries) = listing
        .split_once("\n----------\n")
        .context("missing archive listing")?;
    ensure!(header.lines().any(|l| l == "Type = Nsis"), "expected NSIS");
    let contents = dir.join("expanded");
    fs::create_dir_all(&contents)?;
    let solid = header.lines().any(|line| line == "Solid = +");
    let mut count = 0usize;
    let mut size = 0u64;
    for (index, block) in entries.trim_end().split("\n\n").enumerate() {
        ensure!(index < 50_000, "package entry limit exceeded");
        let fields: BTreeMap<_, _> = block.lines().filter_map(|l| l.split_once(" = ")).collect();
        let name = *fields.get("Path").context("member without path")?;
        ensure!(!name.starts_with('@'), "listfile member unsupported");
        let path = contents.join(member_path(name)?);
        if fields.get("Folder") == Some(&"+") {
            fs::create_dir_all(path)?;
            continue;
        }
        count += 1;
        let length = match fields.get("Size").copied() {
            Some("")
                if solid
                    && fields.get("Solid") == Some(&"+")
                    && name.eq_ignore_ascii_case("uninstall.exe") =>
            {
                None
            }
            Some(value) => Some(value.parse::<u64>().context("invalid member size")?),
            None => bail!("missing member size"),
        };
        ensure!(
            fields.get("Encrypted") != Some(&"+"),
            "encrypted installer member"
        );
        fs::create_dir_all(path.parent().context("parent")?)?;
        let mut output = fs::File::create_new(path)?;
        let mut child = scanner(seven, i.temp)
            .args(["x", "-so", "-spd", "-y", "--"])
            .arg(installer)
            .arg(name)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()?;
        let stdout = child.stdout.take().context("extractor output")?;
        let copied = copy_member(
            stdout,
            &mut output,
            length,
            4_000_000_000 - size,
            solid && fields.get("Solid") == Some(&"+"),
        );
        if copied.is_err() {
            let _ = child.kill();
        }
        let status = child.wait()?;
        size += copied?;
        ensure!(status.success(), "member extraction incomplete");
    }
    ensure!(count > 0, "empty NSIS package");
    fs::copy(
        installer,
        dir.join(installer.file_name().context("installer name")?),
    )?;
    Ok(format!(
        "raw NSIS and {count} expanded files ({size} bytes)"
    ))
}
fn secrets(path: &Path, rules: &Path, tmp: &Path, scope: &str) -> Result<String> {
    let report = tmp.join(format!("{scope}.leaks.json"));
    let status = scanner("gitleaks", tmp)
        .arg("dir")
        .arg(path)
        .arg("--config")
        .arg(rules.join("gitleaks.toml"))
        .args([
            "--redact=100",
            "--ignore-gitleaks-allow",
            "--max-archive-depth=1",
            "--no-banner",
            "--log-level=error",
            "--report-format=json",
            "--gitleaks-ignore-path",
        ])
        .arg(tmp.join("empty-ignore"))
        .arg("--report-path")
        .arg(&report)
        .arg("--exit-code=19")
        .stdin(Stdio::null())
        .output()?
        .status;
    ensure!(
        status.code() != Some(19),
        "secret finding(s); redacted output withheld"
    );
    ensure!(status.success(), "scan error {status}");
    ensure!(
        read_json(&report)?.as_array().is_some_and(Vec::is_empty),
        "invalid report or secret finding"
    );
    Ok("0 findings".into())
}
// Syft can identify PE version resources even when the executable exposes none
// of its dependencies. Compare installed material to the build's notice inventory.
fn payload_coverage(pkgs: &[Value], config: &Value) -> Result<()> {
    let rows = config["notices"]
        .as_array()
        .context("missing build notice inventory")?;
    let mut coverage = Vec::new();
    for (prefix, kind) in [("pkg:cargo/", "rust-crate"), ("pkg:npm/", "npm")] {
        let expected: BTreeSet<_> = rows
            .iter()
            .filter_map(|r| r["purl"].as_str())
            .filter(|p| p.starts_with(prefix))
            .collect();
        ensure!(
            !expected.is_empty(),
            "build notice inventory missing {kind}"
        );
        let observed: BTreeSet<_> = pkgs
            .iter()
            .filter(|p| {
                if p["type"] != kind {
                    return false;
                }
                let cataloger = p["foundBy"].as_str().unwrap_or("");
                // Source lockfiles or SBOMs copied into an installer do not prove a linked package.
                if kind == "rust-crate" {
                    cataloger == "cargo-auditable-binary-cataloger"
                } else {
                    // A directory scan never runs Syft's installed-package cataloger (the Marketplace scans
                    // `dir:`), so the only npm evidence it can read is a lock file. The interface is bundled
                    // into the executable, so accept the one lock the installer ships for exactly that purpose
                    // (third-party/npm/package-lock.json, pruned to production packages and checked against
                    // this checkout by the generator), and no other lock file.
                    cataloger == "javascript-lock-cataloger"
                        && p["locations"].as_array().is_some_and(|l| {
                            !l.is_empty()
                                && l.iter().all(|x| {
                                    x["path"].as_str().is_some_and(|s| {
                                        // Syft's path is relative to the scanned folder, which holds the expanded
                                        // installer under expanded/.
                                        let s = format!("/{}", s.replace('\\', "/").trim_start_matches('/'));
                                        s == "/third-party/npm/package-lock.json"
                                            || s == "/expanded/third-party/npm/package-lock.json"
                                    })
                                })
                        })
                }
            })
            .filter_map(|p| p["purl"].as_str())
            .collect();
        let matches = expected.intersection(&observed).count();
        if matches < expected.len() {
            coverage.push(format!("{kind} {matches}/{}", expected.len()));
        }
    }
    ensure!(
        coverage.is_empty(),
        "{} payload records; installed dependency coverage incomplete: {}",
        pkgs.len(),
        coverage.join(", ")
    );
    Ok(())
}

fn inventory(path: &Path, scope: &str, rules: &Path, i: &Inputs) -> Result<String> {
    let sbom = i.temp.join(format!("{scope}.syft.json"));
    let mut cmd = scanner("syft", i.temp);
    cmd.arg(format!("dir:{}", path.display()))
        .arg("--config")
        .arg(rules.join("syft.yaml"))
        .arg("-o")
        .arg(format!("syft-json={}", sbom.display()));
    if scope == "payload" {
        cmd.arg("-o").arg(format!(
            "cyclonedx-json={}",
            i.temp.join("payload.cdx.json").display()
        ));
    }
    run(&mut cmd)?;
    let document = read_json(&sbom)?;
    let pkgs = document["artifacts"]
        .as_array()
        .context("invalid Syft output")?;
    ensure!(!pkgs.is_empty(), "empty dependency coverage");
    if scope == "payload" {
        let cdx = read_json(&i.temp.join("payload.cdx.json"))?;
        ensure!(
            cdx["bomFormat"] == "CycloneDX"
                && cdx["components"].as_array().is_some_and(|a| !a.is_empty()),
            "empty packaged components"
        );
        write_json(&i.out.join("payload.cdx.json"), &cdx)?;
        payload_coverage(pkgs, i.config)?;
    } else {
        for kind in ["rust-crate", "npm"] {
            ensure!(
                pkgs.iter().any(|p| p["type"] == kind),
                "source inventory missing {kind} coverage"
            );
        }
    }
    let count = |kind: &str| {
        pkgs.iter()
            .filter(|package| package["type"] == kind)
            .count()
    };
    Ok(format!(
        "{} packages ({} rust-crate, {} npm)",
        pkgs.len(),
        count("rust-crate"),
        count("npm")
    ))
}
fn vulns(i: &Inputs, scope: &str) -> Result<String> {
    let sbom = i.temp.join(format!("{scope}.syft.json"));
    let report = scanner("grype", i.temp)
        .arg(format!("sbom:{}", sbom.display()))
        .arg("--config")
        .arg(i.temp.join("grype.yaml"))
        .args(["--fail-on", "high", "-o", "json"])
        .stdin(Stdio::null())
        .output()?;
    ensure!(
        matches!(report.status.code(), Some(0 | 2)),
        "Grype scan error {}",
        report.status
    );
    let result: Value = serde_json::from_slice(&report.stdout)?;
    let summary = vulnerability_policy(&result)?;
    ensure!(report.status.success(), "Grype reported a blocking finding");
    Ok(summary)
}
fn vulnerability_policy(result: &Value) -> Result<String> {
    let matches = result["matches"]
        .as_array()
        .context("invalid Grype report")?;
    for m in matches {
        let sev = m["vulnerability"]["severity"]
            .as_str()
            .context("missing severity")?;
        ensure!(
            !matches!(sev.to_ascii_lowercase().as_str(), "high" | "critical"),
            "blocking vulnerability"
        );
    }
    ensure!(
        result
            .get("ignoredMatches")
            .and_then(Value::as_array)
            .is_none_or(Vec::is_empty),
        "unreviewed ignored vulnerability match"
    );
    Ok(format!(
        "0 high or critical; {} remaining matches",
        matches.len()
    ))
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_fix_does_not_exempt_a_high_or_critical_finding() {
        for severity in ["High", "Critical"] {
            let finding = json!({"matches":[{"vulnerability":{"severity":severity,"fix":{"state":"not-fixed"}}}]});
            assert!(vulnerability_policy(&finding).is_err());
        }
        assert!(
            vulnerability_policy(&json!({"matches":[{"vulnerability":{"severity":"Medium"}}]}))
                .is_ok()
        );
        assert!(vulnerability_policy(&json!({"matches":[],"ignoredMatches":[{}]})).is_err());
    }

    #[test]
    fn payload_coverage_cannot_be_satisfied_by_pe_names_or_source_locks() {
        let config = json!({"notices":[{"purl":"pkg:cargo/one@1"},{"purl":"pkg:npm/two@2"}]});
        let mut pkgs = vec![
            json!({"type":"binary","foundBy":"pe-binary-package-cataloger"}),
            json!({"type":"rust-crate","purl":"pkg:cargo/one@1","foundBy":"rust-cargo-lock-cataloger"}),
            json!({"type":"npm","purl":"pkg:npm/two@2","foundBy":"javascript-lock-cataloger","locations":[{"path":"/package-lock.json"}]}),
        ];
        assert!(payload_coverage(&pkgs, &config).is_err());
        pkgs[1]["foundBy"] = "cargo-auditable-binary-cataloger".into();
        // A lock file anywhere else in the payload is not evidence.
        assert!(payload_coverage(&pkgs, &config).is_err());
        pkgs[2]["locations"] = json!([{"path":"\\third-party\\npm\\package-lock.json"}]);
        assert!(payload_coverage(&pkgs, &config).is_ok());
    }

    #[test]
    fn solid_sizes_are_bounded_estimates_and_non_solid_sizes_are_exact() {
        let data = b"1234";
        assert_eq!(
            copy_member(data.as_slice(), &mut io::sink(), None, 4, true).unwrap(),
            4
        );
        assert!(copy_member(data.as_slice(), &mut io::sink(), None, 3, true).is_err());
        assert_eq!(
            copy_member(data.as_slice(), &mut io::sink(), Some(5), 10, true).unwrap(),
            4
        );
        assert!(copy_member(data.as_slice(), &mut io::sink(), Some(5), 10, false).is_err());
        assert!(copy_member(data.as_slice(), &mut io::sink(), Some(4), 3, true).is_err());
        assert!(copy_member([].as_slice(), &mut io::sink(), None, 3, true).is_err());
    }

    #[test]
    fn windows_members_accept_normal_names_and_reject_ambiguous_paths() {
        for ok in ["components/file.dll", "bin/lptdriver.txt"] {
            assert!(member_path(ok).is_ok());
        }
        for bad in [
            "../outside",
            "C:/windows",
            "/absolute",
            "file:alternate",
            "aux.txt",
            "COMÃ‚Â¹.txt",
            "bad.",
        ] {
            assert!(member_path(bad).is_err(), "{bad}");
        }
    }
}
fn notices(i: &Inputs, output: &mut String) -> Result<String> {
    let cdx = read_json(&i.out.join("payload.cdx.json"))?;
    let pkgs = cdx["components"]
        .as_array()
        .context("invalid CycloneDX document")?;
    ensure!(!pkgs.is_empty(), "no packaged components to reconcile");
    let mut included = BTreeSet::new();
    for pkg in pkgs {
        // Syft identifies installer programs and NSIS plugins by file name only (no PURL); key those as file:NAME.
        let key = match pkg["purl"].as_str() {
            Some(p) => p.to_owned(),
            None => format!(
                "file:{}",
                pkg["name"].as_str().context("package without PURL or name")?
            ),
        };
        let purl = key.as_str();
        if !included.insert(purl.to_owned()) {
            continue;
        }
        let rows = i.config["notices"]
            .as_array()
            .context("missing notice inventory")?;
        let matches: Vec<_> = rows.iter().filter(|r| r["purl"] == purl).collect();
        ensure!(matches.len() == 1, "missing or duplicate notice for {purl}");
        let license = matches[0]["license"]
            .as_str()
            .filter(|l| !l.trim().is_empty())
            .context("missing license")?;
        let name = matches[0]["textFile"]
            .as_str()
            .context("missing notice text path")?;
        let file = i.source.join(member_path(name)?);
        let text = fs::read_to_string(&file).context("missing committed license/notice text")?;
        ensure!(!text.trim().is_empty(), "empty license/notice text");
        ensure!(
            !text.contains("PLACEHOLDER:"),
            "placeholder instead of license text for {purl}"
        );
        output.push_str(&format!("\n{purl}\n{license}\n{text}\n"));
    }
    Ok(format!("{} payload package notice(s)", included.len()))
}
pub fn inspect(i: Inputs, checks: &mut Checks, output: &mut String) -> Result<()> {
    let rules = i.market.join("services/validation");
    let empty = || anyhow!("prerequisite failed");
    fs::write(i.temp.join("empty-ignore"), "")?;
    let mut available = BTreeSet::new();
    for (tool, version) in [
        ("gitleaks", "8.30.1"),
        ("syft", "1.51.1"),
        ("grype", "0.118.0"),
    ] {
        if checks.add(&format!("{tool} version"), pin(tool, version, i.temp)) && i.trusted {
            available.insert(tool);
        }
    }
    let payload = i.temp.join("payload");
    let expanded = checks.add("NSIS inspection", expand(&i, &payload));
    let db = checks.add(
        "Grype advisory database",
        (|| {
            ensure!(available.contains("grype"), "pinned Grype unavailable");
            let config = fs::read_to_string(rules.join("grype.yaml"))?;
            // Keep the Marketplace 72-hour age and integrity rules. Use local cache.
            let text = config
                .lines()
                .filter(|l| !l.trim_start().starts_with("cache-dir:"))
                .collect::<Vec<_>>()
                .join("\n");
            let path = i.temp.join("grype.yaml");
            fs::write(&path, text)?;
            let raw = run(scanner("grype", i.temp)
                .args(["db", "status", "-o", "json", "--config"])
                .arg(path))?;
            let data: Value = serde_json::from_slice(&raw)?;
            let built = data["built"]
                .as_str()
                .or_else(|| data["builtAt"].as_str())
                .context("database identity missing")?;
            Ok(format!(
                "local database built {built}, 72h maximum configured"
            ))
        })(),
    );
    let mut payload_valid = false;
    for (scope, path, present) in [
        ("source", i.source, true),
        ("payload", payload.as_path(), expanded),
    ] {
        checks.add(
            &format!("Gitleaks {scope}"),
            if present && available.contains("gitleaks") {
                secrets(path, &rules, i.temp, scope)
            } else {
                Err(empty())
            },
        );
        let valid = checks.add(
            &format!("Syft {scope}"),
            if present && available.contains("syft") {
                inventory(path, scope, &rules, &i)
            } else {
                Err(empty())
            },
        );
        checks.add(
            &format!("Grype {scope}"),
            if valid && db {
                vulns(&i, scope)
            } else {
                Err(empty())
            },
        );
        if scope == "payload" {
            payload_valid = valid;
        }
    }
    let result = if payload_valid {
        notices(&i, output)
    } else {
        let path = i.out.join("payload.cdx.json");
        let mut document = if path.exists() {
            read_json(&path)?
        } else {
            json!({"bomFormat":"CycloneDX","specVersion":"1.6","version":1,"components":[]})
        };
        if document["metadata"]["properties"].is_null() {
            document["metadata"]["properties"] = json!([]);
        }
        document["metadata"]["properties"]
            .as_array_mut()
            .context("invalid SBOM metadata")?
            .push(json!({"name":"reelwright:payload-coverage","value":"incomplete"}));
        document["compositions"] = json!([{"aggregate": "incomplete"}]);
        write_json(&path, &document)?;
        Err(anyhow!(
            "packaged dependency coverage incomplete; notices cannot be reconciled"
        ))
    };
    if result.is_err() {
        output.insert_str(
            0,
            "INCOMPLETE - packaged dependency notices could not be reconciled. See dry-run.json.\n",
        );
    }
    checks.add("third-party notices", result);
    Ok(())
}
