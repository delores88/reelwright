use super::*;
use std::collections::BTreeMap;
struct Flags {
    values: BTreeMap<String, OsString>,
    attachments: Vec<PathBuf>,
}
impl Flags {
    fn parse(args: &[OsString], allowed: &[&str]) -> Result<Self> {
        let mut it = args.iter();
        let mut values = BTreeMap::new();
        let mut attachments = Vec::new();
        while let Some(arg) = it.next() {
            let key = arg.to_str().context("invalid flag")?;
            ensure!(allowed.contains(&key), "unknown option {key}");
            let val = it
                .next()
                .with_context(|| format!("{key} requires a value"))?;
            if key == "--attach" {
                attachments.push(PathBuf::from(val));
            } else {
                ensure!(
                    values.insert(key.to_owned(), val.clone()).is_none(),
                    "repeated option {key}"
                );
            }
        }
        Ok(Self {
            values,
            attachments,
        })
    }
    fn text(&self, key: &str) -> Result<Option<&str>> {
        self.values
            .get(key)
            .map(|s| s.to_str().context("option requires Unicode text"))
            .transpose()
    }
    fn required(&self, key: &str) -> Result<&str> {
        self.text(key)?
            .with_context(|| format!("{key} is required"))
    }
    fn project(&self) -> Result<&Path> {
        Ok(Path::new(
            self.values
                .get("--project")
                .context("--project is required")?,
        ))
    }
}
pub fn cli(args: &[OsString], generate: bool) -> Result<()> {
    let flags = if generate {
        Flags::parse(
            args,
            &[
                "--project",
                "--provider",
                "--resume-request",
                "--model",
                "--effort",
                "--behavior",
                "--attach",
                "--composition-base",
                "--script-timeout-seconds",
                "--library",
            ],
        )?
    } else {
        Flags::parse(args, &["--project"])?
    };
    let report = if generate {
        let selection = |flag| -> Result<Option<String>> {
            let val = flags.text(flag)?.filter(|s| *s != "auto");
            ensure!(
                val.is_none_or(|s| !s.is_empty()
                    && s.len() <= 180
                    && !s.chars().any(char::is_control)),
                "invalid {flag}"
            );
            Ok(val.map(str::to_owned))
        };
        let behavior = flags.text("--behavior")?;
        ensure!(
            behavior.is_none_or(|value| matches!(value, "ask_before_large_changes" | "proceed")),
            "invalid behavior"
        );
        let model = selection("--model")?;
        let effort = selection("--effort")?;
        let library = flags.values.get("--library").map(PathBuf::from);
        let base = flags.text("--composition-base")?;
        ensure!(
            library.is_none() || base.is_some(),
            "--library requires --composition-base"
        );
        let composition = base
            .map(|revision| Composition::new(revision, library))
            .transpose()?;
        stage_request(
            flags.project()?,
            flags.required("--provider")?,
            |previous| SessionOptions {
                model: if flags.values.contains_key("--model") {
                    model.clone()
                } else {
                    previous.model.clone()
                },
                effort: if flags.values.contains_key("--effort") {
                    effort.clone()
                } else {
                    previous.effort.clone()
                },
                behavior: behavior.unwrap_or(&previous.behavior).to_owned(),
            },
            &flags.attachments,
            composition,
            flags
                .text("--script-timeout-seconds")?
                .map(|raw| {
                    raw.parse::<NonZeroU32>().context(
                        "--script-timeout-seconds needs a positive whole number of seconds",
                    )
                })
                .transpose()?,
            flags.text("--resume-request")?,
        )?
    } else {
        validate(&serde_json::from_str(&read_file(
            &flags.project()?.join("script.json"),
        )?)?)?;
        json!({"ok":true,"stage":"validate_script"})
    };
    println!("{report}");
    Ok(())
}
pub fn request_cli(args: &[OsString], switch: bool) -> Result<()> {
    let allowed: &[&str] = if switch {
        &["--project", "--request-id", "--provider"]
    } else {
        &["--project", "--request-id"]
    };
    let flags = Flags::parse(args, allowed)?;
    let provider = if switch {
        Some(flags.required("--provider")?)
    } else {
        None
    };
    println!(
        "{}",
        change_request(flags.project()?, flags.required("--request-id")?, provider)?
    );
    Ok(())
}

pub fn pronunciation_cli(args: &[OsString]) -> Result<()> {
    let flags = Flags::parse(args, &["--project", "--word"])?;
    let mut report = serde_json::to_value(pronunciation_with_start(
        flags.project()?,
        flags.required("--word")?,
        |start| {
            let mut event = serde_json::to_value(start)?;
            event["stage"] = json!("pronunciation");
            event["event"] = json!("PronunciationStarted");
            event["status"] = json!("running");
            let mut stdout = std::io::stdout().lock();
            writeln!(stdout, "{event}")?;
            stdout.flush()?;
            Ok(())
        },
    )?)?;
    report["ok"] = json!(true);
    report["stage"] = json!("pronunciation");
    println!("{report}");
    Ok(())
}

pub fn answer_cli(args: &[OsString]) -> Result<()> {
    let f = Flags::parse(args, &["--project", "--question-id", "--answer"])?;
    println!(
        "{}",
        answer(
            f.project()?,
            f.required("--question-id")?,
            f.required("--answer")?
        )?
    );
    Ok(())
}
pub fn models_cli(args: &[OsString]) -> Result<()> {
    let f = Flags::parse(args, &["--provider"])?;
    let provider = f.required("--provider")?;
    let value = crate::models::list_models(provider, &provider_executable(provider)?)?;
    println!("{value}");
    Ok(())
}
