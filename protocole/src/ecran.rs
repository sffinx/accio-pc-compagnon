//! Valeurs partagées des messages d'écran, sans appel au système.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Eteint,
    Cote,
    Meme,
    Telquel,
}

impl Mode {
    pub const TOUS: [Mode; 4] = [Mode::Eteint, Mode::Cote, Mode::Meme, Mode::Telquel];
    pub fn texte(self) -> &'static str {
        match self {
            Mode::Eteint => "eteint",
            Mode::Cote => "cote",
            Mode::Meme => "meme",
            Mode::Telquel => "telquel",
        }
    }
    pub fn depuis(texte: &str) -> Option<Mode> {
        Self::TOUS.into_iter().find(|m| m.texte() == texte)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Possibilite {
    Possible,
    AucunEcran,
    Impossible,
}

/// Préférences du PC pour la prochaine session. Elles ne changent ni la
/// disposition des moniteurs ni le cadrage décidé sur l’appareil.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Image {
    pub ecran_pc: bool,
    pub qualite: Qualite,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Qualite {
    #[default]
    #[serde(rename = "auto")]
    Auto,
    #[serde(rename = "1080p")]
    Hd,
    #[serde(rename = "1440p")]
    Qhd,
    #[serde(rename = "4k")]
    Uhd,
}

impl Qualite {
    pub const TOUS: [Self; 4] = [Self::Auto, Self::Hd, Self::Qhd, Self::Uhd];
}

impl Image {
    /// Ne jamais dépasser le budget de décodage proposé par le client.
    /// Les deux axes sont bornés, y compris en portrait ou sur écran large.
    pub fn definition(
        self,
        appareil: [u32; 2],
        pc: Option<[u32; 2]>,
    ) -> Result<[u32; 2], &'static str> {
        let [a, b] = appareil;
        if a < 2 || b < 2 {
            return Err("taille_invalide");
        }
        let [l, h] = if self.ecran_pc {
            pc.filter(|[x, y]| *x >= 2 && *y >= 2)
                .ok_or("taille_pc_absente")?
        } else {
            appareil
        };
        let (long, court) = match self.qualite {
            Qualite::Auto => (a.max(b), a.min(b)),
            Qualite::Hd => (1920, 1080),
            Qualite::Qhd => (2560, 1440),
            Qualite::Uhd => (3840, 2160),
        };
        let long = long.min(a.max(b));
        let court = court.min(a.min(b));
        let (x, y) = if l >= h { (long, court) } else { (court, long) };
        if l <= x && h <= y && [l, h] == appareil {
            return Ok(appareil);
        }
        let facteur = (x as f64 / l as f64).min(y as f64 / h as f64).min(1.0);
        // Une seule échelle, au pixel pair le plus proche pour la vidéo 4:2:0.
        let pair = |v: u32, max: u32| {
            (((v as f64 * facteur / 2.0).round() as u32).min(max.min(v) / 2)) * 2
        };
        let taille = [pair(l, x), pair(h, y)];
        if taille.contains(&0) {
            return Err("taille_invalide");
        }
        Ok(taille)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn definition_sans_recadrage_ni_agrandissement() {
        let mut image = Image::default();
        for d in [
            [2796, 1290],
            [2048, 2732],
            [1366, 768],
            [720, 1280],
            [1125, 2436],
        ] {
            assert_eq!(image.definition(d, Some([1920, 1080])), Ok(d));
        }
        image.qualite = Qualite::Hd;
        for (entree, sortie) in [
            ([3840, 2160], [1920, 1080]),
            ([2160, 3840], [1080, 1920]),
            ([2048, 2732], [1080, 1440]),
            ([2796, 1290], [1920, 886]),
            ([720, 1280], [720, 1280]),
            ([1600, 1600], [1080, 1080]),
        ] {
            assert_eq!(image.definition(entree, None), Ok(sortie));
        }
        image.ecran_pc = true;
        assert_eq!(
            image.definition([1440, 2560], Some([2560, 1440])),
            Ok([1920, 1080])
        );
        assert_eq!(
            image.definition([1440, 2560], Some([1024, 768])),
            Ok([1024, 768])
        );
        assert!(image.definition([1920, 1080], None).is_err());
        assert!(image.definition([0, 1080], Some([1920, 1080])).is_err());
        assert!(image.definition([1920, 1080], Some([u32::MAX, 2])).is_err());
    }
}
