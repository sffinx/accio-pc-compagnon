//! Réception HTTPS dans le dossier privé des versions, sans activer le paquet.
use super::{CLE_PUBLIQUE, MANIFESTE_MAX, Version, lire_manifeste_signe};
use crate::installation_windows::{dossiers, socle};
use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub(crate) fn adresse_base(adresse: &str) -> Result<&str, String> {
    let base = adresse.trim_end_matches('/');
    let suite = base
        .strip_prefix("https://")
        .ok_or("Une adresse HTTPS est requise.")?;
    let (autorite, chemin) = suite.split_once('/').unwrap_or((suite, ""));
    let hote = match autorite.split_once(':') {
        Some((hote, port)) if port.parse::<u16>().is_ok_and(|p| p > 0) => hote,
        None => autorite,
        _ => return Err("Port HTTPS invalide.".into()),
    };
    if adresse.len() > 2048
        || hote.is_empty()
        || hote.split('.').any(|s| {
            s.is_empty()
                || s.starts_with('-')
                || s.ends_with('-')
                || !s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    {
        return Err("Nom de serveur HTTPS invalide.".into());
    }
    if !chemin.is_empty() {
        super::chemin_relatif(chemin)?;
    }
    Ok(base)
}

// Le verrou du socle couvre le contrôle, le remplacement du reçu et la réception du contenu.
fn memoriser(
    cache: &Path,
    paquet: &super::PaquetVerifie,
    cle: &[u8],
    windows: u32,
) -> Result<(), String> {
    let fichier = cache.join("dernier-manifeste");
    match std::fs::symlink_metadata(&fichier) {
        Ok(_) => {
            let precedent = super::PaquetVerifie::lire_recu(cache, cle, windows)?;
            if precedent.json == paquet.json {
                return Ok(());
            }
            if paquet.manifeste.sequence <= precedent.manifeste.sequence
                || paquet.manifeste.version < precedent.manifeste.version
            {
                return Err(
                    "Paquet antérieur ou séquence déjà attribuée : téléchargement refusé.".into(),
                );
            }
            // Seules la copie privée obsolète et sa préparation interrompue sont récupérables.
            let ancienne = precedent.manifeste.sequence;
            for nom in [ancienne.to_string(), format!("preparation-{ancienne}")] {
                let cible = cache.join(nom);
                if cible
                    .try_exists()
                    .map_err(|e| format!("État du cache de mise à jour : {e}"))?
                {
                    precedent.verifier_entrees(&cible)?;
                    crate::installation_windows::fichiers::retirer_arbre(cache, &cible)?;
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("Lecture du reçu de mise à jour : {e}")),
    }
    let recu = [paquet.signature.as_slice(), paquet.json.as_slice()].concat();
    crate::config_moteur::ecrire_atomique(&fichier, &recu)
}

fn recevoir(
    versions: &Path,
    cle: &[u8],
    minimum: (u64, Version),
    windows: u32,
    installe: Option<(&super::PaquetVerifie, &Path)>,
    mut obtenir: impl FnMut(&str, u64, &mut dyn Write) -> Result<(), String>,
) -> Result<PathBuf, String> {
    let mut json = Vec::new();
    let mut signature = Vec::new();
    obtenir("manifeste.json", MANIFESTE_MAX as u64, &mut json)?;
    obtenir("manifeste.sig", 64, &mut signature)?;
    if let Some((courant, chemin)) = installe
        && courant.json == json
        && courant.signature == signature
    {
        return Ok(chemin.to_path_buf());
    }
    let paquet = lire_manifeste_signe(json, signature, cle, minimum.0, minimum.1, windows)?;
    memoriser(versions, &paquet, cle, windows)?;
    paquet.preparer_depuis(versions, true, |destination| {
        for f in &paquet.manifeste().fichiers {
            let cible = destination.join(&f.chemin);
            // Les entrées de cette préparation privée ont été contrôlées sous le verrou.
            if cible
                .try_exists()
                .map_err(|e| format!("État du fichier téléchargé : {e}"))?
            {
                if super::verifier_fichier(f, destination).is_ok() {
                    continue;
                }
                std::fs::remove_file(&cible)
                    .map_err(|e| format!("Retrait du fichier incomplet : {e}"))?;
            }
            std::fs::create_dir_all(cible.parent().ok_or("Parent de fichier absent.")?)
                .map_err(|e| format!("Création du dossier du paquet : {e}"))?;
            let mut fichier = std::fs::File::create_new(&cible)
                .map_err(|e| format!("Création du fichier du paquet : {e}"))?;
            obtenir(&f.chemin, f.taille, &mut fichier)?;
            fichier
                .sync_all()
                .map_err(|e| format!("Enregistrement du fichier du paquet : {e}"))?;
            drop(fichier);
            if let Err(erreur) = super::verifier_fichier(f, destination) {
                std::fs::remove_file(&cible)
                    .map_err(|e| format!("{erreur} Retrait du fichier invalide : {e}"))?;
                return Err(erreur);
            }
        }
        Ok(())
    })
}

fn transferer(
    systeme: &Path,
    url: &str,
    limite: u64,
    secondes: u64,
    cible: &mut dyn Write,
) -> Result<(), String> {
    let system32 = systeme.join("System32");
    let mut enfant = Command::new(system32.join("curl.exe"))
        .current_dir(&system32)
        .env_clear()
        .env("SystemRoot", systeme)
        .args([
            "--disable",
            "--silent",
            "--globoff",
            "--proto",
            "=https",
            "--fail",
            "--connect-timeout",
            "10",
            "--max-time",
            &secondes.to_string(),
            "--max-filesize",
            &limite.max(1).to_string(),
            "--write-out",
            "%{stderr}%{response_code}",
            "--url",
            url,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(0x08000000) // CREATE_NO_WINDOW
        .spawn()
        .map_err(|e| format!("Démarrage du client HTTPS de Windows : {e}"))?;
    // Invariant de Command : Stdio::piped a fourni ce handle lors du spawn réussi.
    let sortie = enfant.stdout.take().expect("sortie redirigée");
    let copie = std::io::copy(&mut sortie.take(limite + 1), cible);
    if !matches!(copie, Ok(n) if n <= limite) {
        let _ = enfant.kill();
        let _ = enfant.wait();
        return match copie {
            Err(e) => Err(format!("Écriture du téléchargement : {e}")),
            _ => Err("Réponse HTTPS trop volumineuse.".into()),
        };
    }
    let resultat = enfant
        .wait_with_output()
        .map_err(|e| format!("Fin du transfert HTTPS : {e}"))?;
    let statut = String::from_utf8_lossy(&resultat.stderr);
    if !resultat.status.success() || statut != "200" {
        return Err(format!(
            "Échec du téléchargement HTTPS (HTTP {statut}, client {}).",
            resultat.status
        ));
    }
    Ok(())
}

pub fn preparer(adresse: &str) -> Result<PathBuf, String> {
    adresse_base(adresse)?;
    let windows = crate::materiel::version_windows()?.build;
    let lieux = dossiers::Emplacements::systeme(false)?;
    let _verrou = socle::verrou(&lieux)?;
    let versions = lieux.programmes.join("Versions");
    let minimum = socle::version_installee(&versions, windows)?;
    let cache = socle::cache_telechargement(&versions)?;
    charger(adresse, &cache, minimum, windows, None)
}

pub(crate) fn charger(
    adresse: &str,
    cache: &Path,
    minimum: (u64, Version),
    windows: u32,
    installe: Option<(&super::PaquetVerifie, &Path)>,
) -> Result<PathBuf, String> {
    let base = adresse_base(adresse)?;
    let systeme = dossiers::windows()?;
    let fin = Instant::now() + Duration::from_secs(900);
    recevoir(
        cache,
        &CLE_PUBLIQUE,
        minimum,
        windows,
        installe,
        |nom, taille, sortie| {
            let secondes = fin.saturating_duration_since(Instant::now()).as_secs();
            if secondes == 0 {
                return Err("Délai de téléchargement du paquet dépassé.".into());
            }
            transferer(&systeme, &format!("{base}/{nom}"), taille, secondes, sortie)
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};

    #[test]
    #[ignore = "connexion HTTPS réelle au serveur du projet curl"]
    fn transfert_https_windows() {
        let systeme = dossiers::windows().unwrap();
        let mut corps = Vec::new();
        let url = "https://curl.se/robots.txt";
        transferer(&systeme, url, 65536, 20, &mut corps).unwrap();
        assert!(!corps.is_empty());
        assert!(transferer(&systeme, url, 1, 20, &mut Vec::new()).is_err());
    }

    #[test]
    fn adresse_https_sans_identifiants_ni_options() {
        assert_eq!(
            adresse_base("https://exemple.fr:8042/versions/").unwrap(),
            "https://exemple.fr:8042/versions"
        );
        for valeur in [
            "http://exemple.fr",
            "file:///test",
            "https://",
            "https://a@b",
            "https://a:0",
            "https://a/../secret",
            "https://a/b?jeton=x",
            "https://a/%2e",
        ] {
            assert!(adresse_base(valeur).is_err(), "{valeur}");
        }
    }

    #[test]
    fn reception_verifie_la_signature_avant_le_contenu_et_publie_apres_le_dernier_controle() {
        let racine = std::env::temp_dir().join(format!("accio-reception-{}", std::process::id()));
        std::fs::create_dir(&racine).unwrap();
        let source = racine.join("source");
        let versions = racine.join("versions");
        std::fs::create_dir(&versions).unwrap();
        let m = crate::mises_a_jour::tests::paquet_test(&source, b"compagnon");
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&aws_lc_rs::rand::SystemRandom::new()).unwrap();
        let cle = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let publier = |m: &super::super::Manifeste| {
            let json = serde_json::to_vec(m).unwrap();
            std::fs::write(source.join("manifeste.sig"), cle.sign(&json)).unwrap();
            std::fs::write(source.join("manifeste.json"), json).unwrap();
        };
        publier(&m);
        let courant = super::super::verifier_paquet_avec_cle(
            &source,
            cle.public_key().as_ref(),
            0,
            Version::default(),
            22000,
        )
        .unwrap();
        let mut demandes = Vec::new();
        let sans_changement = recevoir(
            &versions,
            cle.public_key().as_ref(),
            (m.sequence, m.version),
            22000,
            Some((&courant, &source)),
            |nom, _, cible| {
                demandes.push(nom.to_string());
                cible
                    .write_all(&std::fs::read(source.join(nom)).unwrap())
                    .unwrap();
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(sans_changement, source);
        assert_eq!(demandes, ["manifeste.json", "manifeste.sig"]);
        let essai = |minimum, corrompre: &str| {
            let mut noms = Vec::new();
            let resultat = recevoir(
                &versions,
                cle.public_key().as_ref(),
                (minimum, Version::default()),
                22000,
                None,
                |nom, limite, cible| {
                    let mut contenu = std::fs::read(source.join(nom)).unwrap();
                    if nom == corrompre {
                        contenu[0] ^= 1;
                    }
                    assert!(contenu.len() as u64 <= limite);
                    cible.write_all(&contenu).unwrap();
                    noms.push(nom.to_string());
                    Ok(())
                },
            );
            (resultat, noms.len())
        };
        for (minimum, nom, requetes) in [
            (0, "manifeste.sig", 2),
            (m.sequence, "", 2),
            (0, "accio-pc.exe", 3),
        ] {
            let (r, n) = essai(minimum, nom);
            assert!(r.is_err());
            assert_eq!(n, requetes);
            assert!(!versions.join(m.sequence.to_string()).exists());
            let preparation = versions.join(format!("preparation-{}", m.sequence));
            assert!(!preparation.join("accio-pc.exe").exists());
            assert!(!preparation.join("manifeste.sig").exists());
        }
        let mut demandes = Vec::new();
        let coupure = recevoir(
            &versions,
            cle.public_key().as_ref(),
            (0, Version::default()),
            22000,
            None,
            |nom, _, cible| {
                demandes.push(nom.to_string());
                if nom == m.fichiers[1].chemin {
                    cible.write_all(b"a").unwrap();
                    return Err("Connexion interrompue.".into());
                }
                cible
                    .write_all(&std::fs::read(source.join(nom)).unwrap())
                    .unwrap();
                Ok(())
            },
        );
        assert!(coupure.is_err());
        assert_eq!(demandes.len(), 4);
        let preparation = versions.join(format!("preparation-{}", m.sequence));
        std::fs::write(preparation.join("manifeste.json"), b"{").unwrap();
        let intrus = preparation.join("inconnue.dll");
        std::fs::write(&intrus, b"etranger").unwrap();
        let (r, n) = essai(0, "");
        assert!(r.is_err() && n == 2);
        assert!(intrus.exists());
        std::fs::remove_file(intrus).unwrap();
        let (r, n) = essai(0, "");
        assert!(r.is_ok());
        assert_eq!(
            n,
            m.fichiers.len() + 1,
            "premier fichier redemandé après coupure"
        );
        assert_eq!(essai(0, "").1, 2);
        let mut autre = m.clone();
        autre.sequence += 2;
        publier(&autre);
        assert!(essai(0, "").0.is_ok());
        autre.sequence -= 1;
        publier(&autre);
        let (r, n) = essai(0, "");
        assert!(r.is_err() && n == 2, "séquence intermédiaire acceptée");
        autre.sequence += 1;
        autre.profil_nvidia = !autre.profil_nvidia;
        publier(&autre);
        let (r, n) = essai(0, "");
        assert!(r.is_err() && n == 2, "manifeste de remplacement accepté");
        autre.sequence += 1;
        autre.version = Version::default();
        publier(&autre);
        let (r, n) = essai(0, "");
        assert!(r.is_err() && n == 2, "version antérieure acceptée");
        std::fs::write(versions.join("dernier-manifeste"), b"incomplet").unwrap();
        publier(&m);
        let (r, n) = essai(0, "");
        assert!(r.is_err() && n == 2, "reçu illisible ignoré");
        std::fs::remove_dir_all(racine).unwrap();
    }
}
