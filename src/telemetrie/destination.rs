//! Le répertoire est indépendant du serveur de collecte. Un fichier signé contient
//! une URL HTTPS ou null (suspension). Aucune redirection HTTP n'est suivie.
use crate::mises_a_jour::telechargement::{adresse_base, transferer};
use accio_pc_securite::publication::{self, ClesPublication};
use serde::Deserialize;
use std::{fs, path::Path};

const ANNUAIRE: &str = "https://sffinx.github.io/accio-pc-compagnon/windows/alpha/diagnostics";
const VALIDITE_MAX: u64 = 31 * 86400;
const MAX_JSON: u64 = 3072;

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Destination {
    usage: String,
    sequence: u64,
    emission: u64,
    expiration: u64,
    pub url: Option<String>,
}
impl Destination {
    pub fn hote(&self) -> Option<&str> {
        self.url
            .as_deref()?
            .strip_prefix("https://")?
            .split('/')
            .next()
    }
    fn lire(json: &[u8], signature: &[u8], cles: ClesPublication<'_>) -> Result<Self, String> {
        publication::verifier(cles, json, signature).map_err(|e| e.to_string())?;
        let d: Destination = serde_json::from_slice(json).map_err(|e| e.to_string())?;
        if d.usage != "accio-diagnostics-v1"
            || d.sequence == 0
            || d.expiration <= d.emission
            || d.expiration - d.emission > VALIDITE_MAX
        {
            return Err("Durée ou usage de la configuration de diagnostic invalide.".into());
        }
        if let Some(url) = &d.url {
            adresse_base(url)?;
            if d.hote()
                .is_none_or(|h| url != &format!("https://{h}/accio/v1/rapports"))
                || url.contains(['?', '#', '@', '%'])
            {
                return Err("Adresse de collecte invalide.".into());
            }
        }
        Ok(d)
    }
    fn verifier(&self, avant: Option<&Self>, instant: u64) -> Result<(), String> {
        if self.emission > instant || self.expiration <= instant {
            return Err(
                "La configuration de diagnostic a expiré ou n’est pas encore valide.".into(),
            );
        }
        if avant.is_some_and(|a| {
            a.sequence > self.sequence || (a.sequence == self.sequence && a != self)
        }) {
            return Err("La configuration de diagnostic a déjà été remplacée.".into());
        }
        Ok(())
    }
}

fn ouvrir(contenu: &[u8]) -> Result<Destination, String> {
    let (signature, json) = contenu
        .split_at_checked(publication::SIGNATURE)
        .ok_or("Signature absente.")?;
    Destination::lire(json, signature, publication::ACCIO)
}
fn cache(dir: &Path) -> Result<Option<Destination>, String> {
    let p = dir.join("destination.sigjson");
    if !p.try_exists().map_err(super::erreur)? {
        return Ok(None);
    }
    ouvrir(&crate::mises_a_jour::lire_borne(
        &p,
        MAX_JSON + publication::SIGNATURE as u64,
    )?)
    .map(Some)
}
pub(super) fn actuelle(dir: &Path) -> Option<Destination> {
    let d = cache(dir).ok()??;
    d.verifier(None, super::maintenant()).ok()?;
    Some(d)
}
pub(super) fn rafraichir(dir: &Path) -> Result<Destination, String> {
    let systeme = crate::installation_windows::dossiers::windows()?;
    let mut contenu = Vec::new();
    transferer(
        &systeme,
        &format!("{ANNUAIRE}/destination.bin"),
        MAX_JSON + publication::SIGNATURE as u64,
        8,
        &mut contenu,
    )?;
    let d = ouvrir(&contenu)?;
    fs::create_dir_all(dir).map_err(super::erreur)?;
    let verrou = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("destination.lock"))
        .map_err(super::erreur)?;
    verrou.lock().map_err(super::erreur)?;
    let avant = cache(dir)?;
    d.verifier(avant.as_ref(), super::maintenant())?;
    if avant.as_ref() != Some(&d) {
        let temp = dir.join("destination.tmp");
        fs::write(&temp, &contenu).map_err(super::erreur)?;
        fs::rename(temp, dir.join("destination.sigjson")).map_err(super::erreur)?;
    }
    Ok(d)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn changer_suspendre_et_refuser_les_rejeux() {
        let ed = publication::generer_ed25519().unwrap();
        let (ml, pub_ml) = publication::generer_mldsa87().unwrap();
        let s = publication::Signataire::depuis_pkcs8(&ed, &ml).unwrap();
        let cles = ClesPublication {
            ed25519: &s.ed25519_publique(),
            mldsa87: &pub_ml,
        };
        let lire = |seq: u64, url: Option<&str>| {
            let json=serde_json::to_vec(&serde_json::json!({"usage":"accio-diagnostics-v1","sequence":seq,"emission":10,"expiration":100,"url":url})).unwrap();
            let signature = s.signer(&json).unwrap();
            assert!(Destination::lire(&json, &signature, publication::ACCIO).is_err());
            Destination::lire(&json, &signature, cles)
        };
        let a = lire(1, Some("https://premier.invalid/accio/v1/rapports")).unwrap();
        let b = lire(2, Some("https://suivant.invalid:443/accio/v1/rapports")).unwrap();
        let c = lire(3, None).unwrap();
        assert_eq!(b.hote(), Some("suivant.invalid:443"));
        assert!(b.verifier(Some(&a), 80).is_ok());
        assert!(c.verifier(Some(&b), 80).is_ok());
        assert!(a.verifier(Some(&c), 80).is_err());
        assert!(b.verifier(None, 100).is_err());
        assert!(lire(3, Some("http://x.invalid/accio/v1/rapports")).is_err());
        assert!(lire(3, Some("https://x@x.invalid/accio/v1/rapports")).is_err());
        assert!(
            lire(3, Some("https://x.invalid/accio/v1/rapports"))
                .unwrap()
                .verifier(Some(&c), 80)
                .is_err()
        );
    }
}
