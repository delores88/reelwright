use crate::{
    library::display,
    tools::{self, Places},
};
use serde::Serialize;
use std::{collections::BTreeMap, path::Path};

pub const BLENDER_DOWNLOAD: &str = "https://www.blender.org/download/";

/// Each example is an executable and its argv. Paths can contain spaces.
/// The provider runs in the film root and inherits its normal shell PATH.
#[derive(Debug, Serialize)]
pub struct Toolkit {
    pub cwd: String,
    pub directories: BTreeMap<String, String>,
    pub tools: BTreeMap<String, String>,
    pub env: BTreeMap<String, String>,
    pub commands: BTreeMap<String, Vec<String>>,
    pub blender_download_url: Option<&'static str>,
}

pub fn toolkit(places: &Places, film: &Path) -> Toolkit {
    let paths = tools::creative_parts(places)
        .into_iter()
        .map(|(key, path)| (key, display(&path)))
        .collect::<BTreeMap<_, _>>();
    let mut env = BTreeMap::new();
    for (key, name) in [
        ("rw", "RW_EXE"),
        ("motion", "RW_MOTION_EXE"),
        ("ffmpeg", "RW_FFMPEG_EXE"),
        ("voice", "RW_VOICE_EXE"),
        ("weights", "RW_MING_WEIGHTS"),
        ("anchor", "RW_CHARLOTTE_ANCHOR"),
        ("blender", "RW_BLENDER_EXE"),
    ] {
        if let Some(path) = paths.get(key) {
            env.insert(name.into(), path.clone());
        }
    }
    let mut commands = BTreeMap::new();
    let mut add = |name: &str, tool: &str, args: &[&str]| {
        if let Some(path) = paths.get(tool) {
            let mut argv = vec![path.clone()];
            argv.extend(args.iter().map(|s| s.to_string()));
            commands.insert(name.to_string(), argv);
        }
    };
    add("ffmpeg_help", "ffmpeg", &["-hide_banner", "-h"]);
    add("engine_help", "rw", &["--help"]);
    add("available_music", "rw", &["music", "list", "."]);
    add("find_music", "rw", &["music", "search", "<search words>"]);
    add("import_music", "rw", &["music", "import", "--help"]);
    // 0.9.2, the interview tools (.reelwright/reference/INTERVIEW.md).
    add("list_sentences", "rw", &["timeline", "sentences", ".", "--source", "<assets/raw/A001.mp4>"]);
    add("cut_interview", "rw", &["timeline", "cut", ".", "--source", "<assets/raw/A001.mp4>", "--keep", "s1-4", "--keep", "s9", "--replace"]);
    add("check_joins", "rw", &["timeline", "joins", "."]);
    add("set_look", "rw", &["timeline", "look", ".", "--items", "all", "--log", "slog3_cine", "--lut", "<assets/Look.cube>"]);
    add("portrait_short", "rw", &["timeline", "short", ".", "--name", "<teaser>", "--from", "<seconds>", "--to", "<seconds>", "--aspect", "4:5", "--render"]);
    add(
        "check_composition",
        "rw",
        &["film", "scenes", "validate", "."],
    );
    if let Some(ffmpeg) = paths.get("ffmpeg") {
        add(
            "render_composition",
            "motion",
            &["film", "--project", ".", "--ffmpeg", ffmpeg],
        );
    }
    if let (Some(weights), Some(anchor)) = (paths.get("weights"), paths.get("anchor")) {
        add(
            "narrate_with_charlotte",
            "voice",
            &[
                "film",
                "--project",
                ".",
                "--weights",
                weights,
                "--anchor",
                anchor,
            ],
        );
    }
    add(
        "blender_render",
        "blender",
        &["--background", "<scene.blend>", "--render-frame", "1"],
    );
    add("python_version", "python", &["--version"]);
    add("node_version", "node", &["--version"]);
    add("ssh_version", "ssh", &["-V"]);
    let directories = ["assets", "work", "work/previews", "out"]
        .into_iter()
        .map(|rel| (rel.to_owned(), display(&film.join(rel))))
        .collect();
    Toolkit {
        cwd: display(film),
        directories,
        blender_download_url: (!paths.contains_key("blender")).then_some(BLENDER_DOWNLOAD),
        tools: paths,
        env,
        commands,
    }
}
