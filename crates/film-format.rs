//! The logical canvas for each film shape. Templates lay out in these units at every resolution.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FilmFormat {
    pub aspect_ratio: &'static str,
    pub width: u32,
    pub height: u32,
}

pub const FORMATS: [FilmFormat; 4] = [
    FilmFormat {
        aspect_ratio: "16:9",
        width: 1920,
        height: 1080,
    },
    FilmFormat {
        aspect_ratio: "9:16",
        width: 1080,
        height: 1920,
    },
    FilmFormat {
        aspect_ratio: "1:1",
        width: 1080,
        height: 1080,
    },
    FilmFormat {
        aspect_ratio: "4:5",
        width: 1080,
        height: 1350,
    },
];
