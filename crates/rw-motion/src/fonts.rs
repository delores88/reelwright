//! Font sources are explicit so the film and its render helpers shape the same bytes.

use skia_safe::{Data, Font, FontHinting, FontMgr, Typeface, font::Edging};

static INTER_400: &[u8] = include_bytes!("../assets/fonts/Inter-Regular.ttf");
static INTER_600: &[u8] = include_bytes!("../assets/fonts/Inter-SemiBold.ttf");
static SOURCE_SERIF_400: &[u8] = include_bytes!("../assets/fonts/SourceSerif4-Regular.otf");

/// The byte identity also participates in picture receipts for bundled faces.
pub fn bundled_bytes(name: &str) -> Option<&'static [u8]> {
    match name {
        "Inter Regular" => Some(INTER_400),
        "Inter SemiBold" => Some(INTER_600),
        "Source Serif 4 Regular" => Some(SOURCE_SERIF_400),
        _ => None,
    }
}

pub struct Fonts {
    regular: Typeface,
    semibold: Typeface,
    serif: Typeface,
}

impl Fonts {
    pub fn load() -> anyhow::Result<Self> {
        let mgr = FontMgr::new();
        let regular = mgr
            .new_from_data(Data::new_copy(INTER_400), None)
            .ok_or_else(|| anyhow::anyhow!("Inter Regular failed to load"))?;
        let semibold = mgr
            .new_from_data(Data::new_copy(INTER_600), None)
            .ok_or_else(|| anyhow::anyhow!("Inter SemiBold failed to load"))?;
        let serif = mgr
            .new_from_data(Data::new_copy(SOURCE_SERIF_400), None)
            .ok_or_else(|| anyhow::anyhow!("Source Serif 4 Regular failed to load"))?;
        Ok(Self { regular, semibold, serif })
    }

    /// V1 templates choose Inter by weight.
    pub fn font(&self, size: f32, weight: f32) -> Font {
        let tf = if weight < 550.0 { &self.regular } else { &self.semibold };
        Self::from_face(tf, size)
    }

    pub fn named(&self, name: &str, size: f32) -> anyhow::Result<Font> {
        let face = match name {
            "Inter Regular" => &self.regular,
            "Inter SemiBold" => &self.semibold,
            "Source Serif 4 Regular" => &self.serif,
            _ => anyhow::bail!("Unknown bundled font {name:?}."),
        };
        Ok(Self::from_face(face, size))
    }

    /// Load the first face of an admitted TTF/OTF directly without searching system fonts.
    pub fn from_bytes(bytes: &[u8], size: f32) -> anyhow::Result<Font> {
        let face = FontMgr::new()
            .new_from_data(Data::new_copy(bytes), None)
            .ok_or_else(|| anyhow::anyhow!("Skia could not load the supplied font."))?;
        Ok(Self::from_face(&face, size))
    }

    fn from_face(face: &Typeface, size: f32) -> Font {
        let mut f = Font::from_typeface(face.clone(), size);
        f.set_edging(Edging::AntiAlias);
        f.set_hinting(FontHinting::None);
        f.set_subpixel(true);
        f.set_linear_metrics(true);
        f.set_baseline_snap(false);
        f
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_selects_each_face_by_its_bytes() -> anyhow::Result<()> {
        let fonts = Fonts::load()?;
        for (name, family) in [
            ("Inter Regular", "Inter"),
            ("Inter SemiBold", "Inter"),
            ("Source Serif 4 Regular", "Source Serif 4"),
        ] {
            let loaded = fonts.named(name, 48.0)?;
            let from_file = Fonts::from_bytes(bundled_bytes(name).unwrap(), 48.0)?;
            assert_eq!(loaded.typeface().family_name(), family);
            assert_eq!(loaded.measure_str("Workshop", None).0, from_file.measure_str("Workshop", None).0);
        }
        assert!(fonts.named("Missing", 48.0).is_err());
        assert!(Fonts::from_bytes(b"invalid font", 48.0).is_err());
        Ok(())
    }
}
