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
