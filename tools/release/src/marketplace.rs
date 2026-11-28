use super::*;

const CONTRACT_COMMIT: &str = "79dc5df00c79c0c1e5e47c079bdbd5099ee4db47";
const REPO: &str = "delores88/reelwright";
// The repository ID pinned by the installed updater. A replacement at the same URL must fail.
const REPO_ID: u64 = 1_474_699_701;

pub fn trusted_checkout(dir: &Path) -> Result<String> {
    ensure!(
        git(dir, &["rev-parse", "HEAD"])? == CONTRACT_COMMIT,
        "expected Marketplace commit {CONTRACT_COMMIT}"
    );
    git(
        dir,
        &[
            "diff",
            "--quiet",
            "HEAD",
            "--",
            "packages/contracts",
            "services/validation",
            "package.json",
            "package-lock.json",
        ],
    )?;
    Ok(CONTRACT_COMMIT.into())
}
fn api_with(endpoint: &str, options: &[&str]) -> Result<Value> {
    ensure!(
        env::var_os("RW_RELEASE_LOCAL_ONLY").as_deref() != Some(std::ffi::OsStr::new("1")),
        "live GitHub metadata disabled for this local-only run"
    );
    Ok(serde_json::from_slice(&run(Command::new("gh")
        .env("GH_PROMPT_DISABLED", "1")
        .arg("api").args(options).arg(endpoint))?)?)
}
fn api(endpoint: &str) -> Result<Value> {
    api_with(endpoint, &[])
}
fn entries(endpoint: &str) -> Result<Vec<Value>> {
    let pages: Vec<Vec<Value>> = serde_json::from_value(api_with(endpoint, &["--paginate", "--slurp"])?)?;
    Ok(pages.into_iter().flatten().collect())
}
fn resolve_tag(tag: &str) -> Result<String> {
    let reference = api(&format!("repos/{REPO}/git/ref/tags/{tag}"))?;
    ensure!(
        reference["ref"] == format!("refs/tags/{tag}"),
        "tag ref mismatch"
    );
    let mut obj = reference["object"].clone();
    for _ in 0..8 {
        let sha = obj["sha"].as_str().context("tag object missing")?;
        ensure!(
            sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid object ID"
        );
        match obj["type"].as_str() {
            Some("commit") => return Ok(sha.into()),
            Some("tag") => obj = api(&format!("repos/{REPO}/git/tags/{sha}"))?["object"].clone(),
            _ => bail!("unexpected tag object"),
        }
    }
    bail!("excessively nested annotated tag")
}
pub fn identity(
    config: &Value,
    head: &str,
    filename: &str,
    m: &mut Value,
    checks: &mut Checks,
) -> Option<Value> {
    let url = format!("https://github.com/{REPO}");
    m["repository"] = json!({"id":null,"url":url});
    checks.add(
        "GitHub repository",
        (|| {
            let remote = api(&format!("repos/{REPO}"))?;
            ensure!(
                remote["full_name"] == REPO
                    && remote["private"] == false
                    && remote["id"].as_u64() == Some(REPO_ID)
                    && remote["html_url"] == url,
                "unexpected repository"
            );
            m["repository"]["id"] = REPO_ID.into();
            Ok(format!("{REPO}, public, id {REPO_ID}"))
        })(),
    );
    let tag = config["tag"].as_str().unwrap_or("");
    let version = tag.strip_prefix('v').unwrap_or(tag);
    let prerelease = version.split('+').next().unwrap_or(version).contains('-');
    m["release"] = json!({"id":null,"version":version,"tag":tag,"channel":if prerelease {"beta"} else {"stable"},"sourceCommit":head});
    m["artifacts"][0]["filename"] = filename.into();
    m["artifacts"][0]["assetId"] = Value::Null;
    let mut result = None;
    checks.add(
        "GitHub release, tag and NSIS asset",
        (|| {
            safe_name(tag)?;
            // The by-tag REST endpoint only returns published releases. The list
            // includes drafts when the authenticated user has repository push access.
            let releases = entries(&format!("repos/{REPO}/releases?per_page=100"))?;
            let mut matching = releases.iter().filter(|release| release["tag_name"] == tag);
            let release = matching.next().with_context(|| format!("no accessible release for {tag}"))?;
            ensure!(matching.next().is_none(), "multiple releases match {tag}");
            ensure!(
                release["tag_name"] == tag && release["prerelease"] == prerelease,
                "release tag or channel mismatch"
            );
            ensure!(
                resolve_tag(tag)? == head,
                "tag source commit differs from scanned source"
            );
            m["release"]["id"] = release["id"]
                .as_u64()
                .filter(|i| *i > 0)
                .context("release ID absent")?
                .into();
            // The release object may paginate its assets separately.
            let rid = m["release"]["id"].as_u64().unwrap();
            let endpoint = format!("repos/{REPO}/releases/{rid}/assets?per_page=100");
            let assets = entries(&endpoint)?;
            let matches: Vec<_> = assets.iter().filter(|asset| asset["name"] == filename).collect();
            ensure!(
                matches.len() == 1,
                "expected exactly one named installer asset"
            );
            let asset = matches[0];
            ensure!(asset["state"] == "uploaded", "installer upload incomplete");
            m["artifacts"][0]["assetId"] = asset["id"]
                .as_u64()
                .filter(|i| *i > 0)
                .context("asset ID absent")?
                .into();
            result = Some(asset.clone());
            Ok(format!("{tag} at {head}, asset {}", asset["id"]))
        })(),
    );
    result
}
pub fn components(m: &Value) -> Result<String> {
    let models = m["models"]
        .as_array()
        .context("pinned voice model inventory absent")?;
    let hosts = m["permissions"]["domains"]
        .as_array()
        .context("approved host inventory absent")?;
    let downloads = m["executableDownloads"]
        .as_array()
        .context("executable download inventory absent")?;
    ensure!(
        !models.is_empty()
            && models
                .iter()
                .all(|v| v["remoteCode"] == false && v["unsafeDeserialization"] == false),
        "model declarations missing or unsafe"
    );
    ensure!(
        downloads.iter().any(|v| v["purpose"]
            .as_str()
            .is_some_and(|purpose| purpose.to_ascii_lowercase().contains("ffmpeg"))),
        "missing ffmpeg declaration"
    );
    for url in models
        .iter()
        .map(|x| &x["source"])
        .chain(downloads.iter().map(|x| &x["url"]))
    {
        let host = url
            .as_str()
            .and_then(|u| u.strip_prefix("https://"))
            .and_then(|s| s.split('/').next())
            .context("invalid component URL")?;
        ensure!(
            hosts.iter().any(|h| h == host),
            "component host missing from domain declarations"
        );
    }
    Ok(format!(
        "{} models and {} executable URLs",
        models.len(),
        downloads.len()
    ))
}
pub fn validate(market: &Path, path: &Path) -> Result<String> {
    // Invoke the pinned TypeScript runtime. A structural JSON schema omits
    // the cross-field and new-publication checks. This is a dev tool only.
    let script = r#"
import fs from 'node:fs';
import {manifestSchema} from './packages/contracts/src/index.ts';
import {publicationArtworkIssues} from './packages/contracts/src/artwork.ts';
const bytes=fs.readFileSync(process.argv[1]);
if (!bytes.length || bytes.length>128000) {console.log('invalid manifest size'); process.exit(1);}
const draft=JSON.parse(bytes);
let r;
try {
  r=manifestSchema.safeParse(draft);
} catch (error) {
  // The pinned HTTPS refinements throw for invalid draft URLs. Expose field paths
  // so the publisher can fix the input without logging its values.
  const unresolved=[];
  function visit(value, path) {
    if (typeof value==='string' && value.startsWith('TODO(lead)')) unresolved.push(path);
    if (value && typeof value==='object') for (const [k,v] of Object.entries(value)) visit(v,path ? path+'.'+k : k);
  }
  visit(draft,'');
  console.log('validator exception '+(error.code || error.name)+'; unresolved draft fields: '+unresolved.join(', '));
  process.exit(1);
}
const errors=r.success ? publicationArtworkIssues(r.data).map(x=>x.path)
                       : r.error.issues.map(x=>x.path.join('.'));
console.log(errors.length ? [...new Set(errors)].join(', ') : 'manifestSchema + publicationArtworkIssues');
process.exit(errors.length ? 1 : 0);
"#;
    let output = Command::new("node")
        .current_dir(market)
        .args(["--import", "tsx", "--input-type=module", "-e", script])
        .arg(path.canonicalize()?)
        .output()?;
    let details = String::from_utf8(output.stdout)?;
    ensure!(
        output.status.success(),
        "exit {}; {}",
        output.status,
        if details.trim().is_empty() {
            "runtime failed"
        } else {
            details.trim()
        }
    );
    Ok(details.trim().into())
}
