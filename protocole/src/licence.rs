//! Format partagé par la saisie et le service. Seul le serveur décide des droits.

pub const LONGUEUR: usize = 26;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Erreur {
    Incomplet(usize),
    Caractere,
    TropLong,
}

pub fn lire(texte: &str) -> Result<String, Erreur> {
    let mut code = String::with_capacity(LONGUEUR);
    for c in texte.chars() {
        if c.is_ascii_whitespace() || c == '-' {
            continue;
        }
        if !c.is_ascii_alphabetic() && !matches!(c, '2'..='7') {
            return Err(Erreur::Caractere);
        }
        if code.len() == LONGUEUR {
            return Err(Erreur::TropLong);
        }
        code.push(c.to_ascii_uppercase());
    }
    if code.len() == LONGUEUR {
        Ok(code)
    } else {
        Err(Erreur::Incomplet(code.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn les_separateurs_ne_comptent_pas_et_une_saisie_vide_ne_verifie_rien() {
        assert_eq!(lire(" - "), Err(Erreur::Incomplet(0)));
        assert_eq!(lire("a-b 2"), Err(Erreur::Incomplet(3)));
        assert_eq!(lire("a1"), Err(Erreur::Caractere));
        assert_eq!(lire("à"), Err(Erreur::Caractere));
        assert_eq!(lire(&"A".repeat(27)), Err(Erreur::TropLong));
        assert_eq!(
            lire("abcde-fghij klmno-pqrst-uvwx27\r\n"),
            Ok("ABCDEFGHIJKLMNOPQRSTUVWX27".into())
        );
    }
}
