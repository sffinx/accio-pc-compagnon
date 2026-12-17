//! Réception HTTPS dans le dossier privé des versions, sans activer le paquet.
use super::{CLES, MANIFESTE_MAX, Origine, SIGNATURE, Version, lire_manifeste_signe};
use crate::installation_windows::{dossiers, socle};
use accio_pc_securite::publication::ClesPublication;
use std::io::{BufRead, BufReader, Read, Write};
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
pub(crate) fn memoriser(
    cache: &Path,
    paquet: &super::PaquetVerifie,
    cles: ClesPublication<'_>,
    windows: u32,
) -> Result<(), String> {
    let fichier = cache.join("dernier-manifeste");
    match std::fs::symlink_metadata(&fichier) {
        Ok(_) => {
            let precedent = super::PaquetVerifie::lire_recu(cache, cles, windows)?;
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
    crate::config_moteur::ecrire_atomique(&fichier, &paquet.recu())
}

// Le dénominateur vient du manifeste authentifié. La progression n’accorde
// aucune confiance aux octets reçus, chaque fichier reste vérifié ensuite.
struct Reception<'a> {
    cible: &'a mut dyn Write,
    suivi: &'a mut dyn FnMut(u64),
}
impl Write for Reception<'_> {
    fn write(&mut self, octets: &[u8]) -> std::io::Result<usize> {
        let n = self.cible.write(octets)?;
        (self.suivi)(n as u64);
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.cible.flush()
    }
}

fn recevoir(
    versions: &Path,
    cles: ClesPublication<'_>,
    minimum: (u64, Version),
    windows: u32,
    installe: Option<(&super::PaquetVerifie, &Path)>,
    mut progression: impl FnMut(u8),
    mut obtenir: impl FnMut(&str, u64, &mut dyn Write) -> Result<(), String>,
) -> Result<PathBuf, String> {
    let mut json = Vec::new();
    let mut signature = Vec::new();
    obtenir("manifeste.json", MANIFESTE_MAX as u64, &mut json)?;
    obtenir("manifeste.sig", SIGNATURE as u64, &mut signature)?;
    if let Some((courant, chemin)) = installe
        && courant.json == json
        && courant.signature == signature
    {
        return Ok(chemin.to_path_buf());
    }
    // Une version locale peut devancer le canal. Authentifier son annonce avant
    // de la comparer, sans jamais mettre en cache une version antérieure.
    let paquet = lire_manifeste_signe(
        json,
        signature,
        cles,
        Origine::Paquet,
        0,
        Version::default(),
        windows,
    )?;
    let annonce = paquet.manifeste();
    if let Some((courant, _)) = installe
        && courant.manifeste().source_mise_a_jour != annonce.source_mise_a_jour
    {
        return Err("Cette mise à jour appartient à un autre canal.".into());
    }
    if let Some((courant, chemin)) = installe
        && annonce.sequence < courant.manifeste().sequence
        && annonce.version < courant.manifeste().version
        && annonce.source_mise_a_jour.is_some()
    {
        return Ok(chemin.to_path_buf());
    }
    annonce.verifier_progression(minimum.0, minimum.1)?;
    memoriser(versions, &paquet, cles, windows)?;
    let total: u128 = annonce.fichiers.iter().map(|f| u128::from(f.taille)).sum();
    let mut recus = 0u128;
    let mut dernier = 0;
    let recu = paquet.preparer_depuis(versions, true, |destination| {
        progression(0);
        let mut avancer = |octets: u64| {
            recus += u128::from(octets);
            if recus < total {
                let pct = (recus * 100 / total) as u8;
                if pct != dernier {
                    progression(pct);
                    dernier = pct;
                }
            }
        };
        for f in &paquet.manifeste().fichiers {
            let cible = destination.join(&f.chemin);
            // Les entrées de cette préparation privée ont été contrôlées sous le verrou.
            if cible
                .try_exists()
                .map_err(|e| format!("État du fichier téléchargé : {e}"))?
            {
                if super::verifier_fichier(f, destination).is_ok() {
                    avancer(f.taille);
                    continue;
                }
                std::fs::remove_file(&cible)
                    .map_err(|e| format!("Retrait du fichier incomplet : {e}"))?;
            }
            std::fs::create_dir_all(cible.parent().ok_or("Parent de fichier absent.")?)
                .map_err(|e| format!("Création du dossier du paquet : {e}"))?;
            let mut fichier = std::fs::File::create_new(&cible)
                .map_err(|e| format!("Création du fichier du paquet : {e}"))?;
            obtenir(
                &f.chemin,
                f.taille,
                &mut Reception {
                    cible: &mut fichier,
                    suivi: &mut avancer,
                },
            )?;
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
    })?;
    progression(100);
    Ok(recu)
}

// Le curl 8.8.0 livré avec certaines éditions de Windows échoue avec Schannel
// dès que --write-out est utilisé (curl/curl#13845). Lire les en-têtes fournis
// par curl, sans les écrire dans le paquet ni accepter de redirection.
fn copier_reponse(source: impl Read, limite: u64, cible: &mut dyn Write) -> Result<(), String> {
    lire_reponse_https(source, limite, cible, &[b"200"])
}

pub(crate) fn lire_reponse_https(
    source: impl Read,
    limite: u64,
    cible: &mut dyn Write,
    acceptes: &[&[u8; 3]],
) -> Result<(), String> {
    let mut lecteur = BufReader::new(source);
    // Borner aussi les en-têtes, y compris les réponses provisoires successives.
    let mut entetes = lecteur.by_ref().take(MANIFESTE_MAX as u64);
    let mut ligne = Vec::new();
    loop {
        ligne.clear();
        entetes
            .read_until(b'\n', &mut ligne)
            .map_err(|e| format!("Lecture du statut HTTPS : {e}"))?;
        let mut champs = ligne.split(|b| b.is_ascii_whitespace());
        let protocole = champs.next().unwrap_or_default();
        let statut = champs.next().unwrap_or_default();
        if !matches!(protocole, b"HTTP/1.0" | b"HTTP/1.1" | b"HTTP/2" | b"HTTP/3")
            || statut.len() != 3
            || !statut.iter().all(u8::is_ascii_digit)
        {
            return Err("Statut HTTPS absent ou invalide.".into());
        }
        let provisoire = statut[0] == b'1' && statut != b"101";
        if !provisoire && !acceptes.iter().any(|&code| statut == code) {
            return Err(format!(
                "Réponse HTTP {} refusée.",
                String::from_utf8_lossy(statut)
            ));
        }
        loop {
            ligne.clear();
            entetes
                .read_until(b'\n', &mut ligne)
                .map_err(|e| format!("Lecture des en-têtes HTTPS : {e}"))?;
            if !ligne.ends_with(b"\n") {
                return Err("En-têtes HTTPS incomplets ou trop longs.".into());
            }
            if ligne == b"\r\n" || ligne == b"\n" {
                break;
            }
        }
        if !provisoire {
            break;
        }
    }
    let taille = std::io::copy(&mut lecteur.take(limite + 1), cible)
        .map_err(|e| format!("Écriture du téléchargement : {e}"))?;
    if taille > limite {
        return Err("Réponse HTTPS trop volumineuse.".into());
    }
    Ok(())
}

pub(crate) fn transferer(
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
            "--include",
            "--suppress-connect-headers",
            "--url",
            url,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(0x08000000) // CREATE_NO_WINDOW
        .spawn()
        .map_err(|e| format!("Démarrage du client HTTPS de Windows : {e}"))?;
    let copie = enfant
        .stdout
        .take()
        .ok_or_else(|| "Sortie du client HTTPS indisponible.".to_string())
        .and_then(|sortie| copier_reponse(sortie, limite, cible));
    if copie.is_err() && enfant.try_wait().is_ok_and(|s| s.is_none()) {
        let _ = enfant.kill();
    }
    let resultat = enfant
        .wait()
        .map_err(|e| format!("Fin du transfert HTTPS : {e}"))?;
    if !resultat.success() {
        return Err(format!(
            "Échec du téléchargement HTTPS (client {resultat}). {}",
            copie.err().unwrap_or_default()
        ));
    }
    copie
}

pub fn preparer(adresse: &str) -> Result<PathBuf, String> {
    adresse_base(adresse)?;
    let windows = crate::materiel::version_windows()?.build;
    let lieux = dossiers::Emplacements::systeme(false)?;
    let _verrou = socle::verrou(&lieux)?;
    let versions = lieux.programmes.join("Versions");
    let actif = socle::version_installee(&versions, windows)?;
    let m = actif.manifeste();
    if m.source_mise_a_jour.as_deref() != Some(adresse) {
        return Err("L’adresse ne correspond pas au canal signé de cette installation.".into());
    }
    let dossier = versions.join(m.sequence.to_string());
    let cache = socle::cache_telechargement(&versions)?;
    depuis_installation(&actif, &dossier, &cache, 0, windows, CLES, |_| {})
}

/// Pour le service, l’adresse et la version proviennent du même manifeste vérifié.
pub(crate) fn depuis_installation(
    courant: &super::PaquetVerifie,
    dossier: &Path,
    cache: &Path,
    refusee: u64,
    windows: u32,
    cles: ClesPublication<'_>,
    progression: impl FnMut(u8),
) -> Result<PathBuf, String> {
    let m = courant.manifeste();
    let adresse = m
        .source_mise_a_jour
        .as_deref()
        .ok_or("Source de mise à jour absente du manifeste installé.")?;
    charger(
        adresse,
        cache,
        cles,
        (m.sequence.max(refusee), m.version),
        windows,
        Some((courant, dossier)),
        progression,
    )
}

fn charger(
    adresse: &str,
    cache: &Path,
    cles: ClesPublication<'_>,
    minimum: (u64, Version),
    windows: u32,
    installe: Option<(&super::PaquetVerifie, &Path)>,
    progression: impl FnMut(u8),
) -> Result<PathBuf, String> {
    let base = adresse_base(adresse)?;
    let systeme = dossiers::windows()?;
    let fin = Instant::now() + Duration::from_secs(900);
    recevoir(
        cache,
        cles,
        minimum,
        windows,
        installe,
        progression,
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

    #[test]
    fn entetes_https_separes_du_contenu_binaire() -> Result<(), String> {
        for version in ["1.0", "1.1", "2", "3"] {
            let mut flux = format!("HTTP/{version} 103 Early Hints\r\nX: test\r\n\r\nHTTP/{version} 200 OK\r\nNom: valeur\r\n\r\n").into_bytes();
            let corps = b"\0\xff\r\nHTTP/1.1 302\r\n";
            flux.extend_from_slice(corps);
            let mut obtenu = Vec::new();
            copier_reponse(flux.as_slice(), corps.len() as u64, &mut obtenu)?;
            assert_eq!(obtenu, corps);
            assert!(copier_reponse(flux.as_slice(), 1, &mut Vec::new()).is_err());
        }
        for statut in [
            "101", "204", "206", "301", "302", "304", "404", "500", "2000", "200x",
        ] {
            let flux = format!("HTTP/1.1 {statut}\r\n\r\ncontenu");
            let mut cible = Vec::new();
            assert!(copier_reponse(flux.as_bytes(), 100, &mut cible).is_err());
            assert!(cible.is_empty());
        }
        for flux in ["", "HTTP/1.1 200 OK\r\n", "200\n\n", "HTTP/2 103\n\n"] {
            assert!(copier_reponse(flux.as_bytes(), 100, &mut Vec::new()).is_err());
        }
        let long = format!(
            "HTTP/1.1 200 OK\r\nX: {}\r\n\r\n",
            "a".repeat(MANIFESTE_MAX)
        );
        assert!(copier_reponse(long.as_bytes(), 100, &mut Vec::new()).is_err());
        Ok(())
    }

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
    #[ignore = "serveur HTTPS local isolé, données fictives sans exécutable utilisable"]
    fn adresse_signee_sur_bouclage() -> Result<(), String> {
        use crate::mises_a_jour::{
            PaquetVerifie,
            tests::{cle, paquet_test},
        };
        use std::fs;
        let port = std::env::var("ACCIO_PORT_HTTPS_TEST")
            .ok()
            .and_then(|s| s.parse::<u16>().ok())
            .filter(|p| *p != 0)
            .ok_or("Port du serveur de test absent.")?;
        let racine = std::env::temp_dir().join(format!("accio-bouclage-{}", std::process::id()));
        fs::create_dir(&racine).map_err(|e| e.to_string())?;
        let source = racine.join("source");
        let cache = racine.join("cache");
        fs::create_dir(&cache).map_err(|e| e.to_string())?;
        let c = cle();
        let mut m = paquet_test(&source, b"essai");
        m.source_mise_a_jour = Some(format!("https://127.0.0.1:{port}/maj/"));
        let json = serde_json::to_vec(&m).unwrap();
        let sig = c.sign(&json);
        let verifier = |octets, signature| {
            lire_manifeste_signe(
                octets,
                signature,
                c.cles(),
                Origine::Installe,
                0,
                Version::default(),
                26100,
            )
        };
        let courant = verifier(json.clone(), sig.clone())?;
        m.source_mise_a_jour = Some("https://example.invalid/".into());
        assert!(verifier(serde_json::to_vec(&m).unwrap(), sig.clone()).is_err());
        let chercher = |refusee| {
            depuis_installation(&courant, &source, &cache, refusee, 26100, c.cles(), |_| {})
        };
        let servir = |json: &[u8], sig: &[u8]| {
            fs::write(source.join("manifeste.json"), json).unwrap();
            fs::write(source.join("manifeste.sig"), sig).unwrap();
        };
        servir(&json, &sig);
        assert_eq!(chercher(0)?, source);
        assert!(!cache.join("dernier-manifeste").exists());
        m.source_mise_a_jour = courant.manifeste().source_mise_a_jour.clone();
        m.sequence += 1;
        m.version = Version(0, 3, 0);
        m.version_minimale = Some(m.version);
        let suivant = serde_json::to_vec(&m).unwrap();
        servir(&suivant, &c.sign(&suivant));
        assert!(chercher(m.sequence).is_err());
        assert!(!cache.join("dernier-manifeste").exists());
        let recu = chercher(0)?;
        assert_eq!(recu, cache.join(m.sequence.to_string()));
        let actif = PaquetVerifie::lire_recu(&cache, c.cles(), 26100)?;
        assert!(
            actif
                .manifeste()
                .obligatoire_pour(courant.manifeste().version)
        );
        actif.verifier_version(&recu)?;
        fs::remove_dir_all(&racine).map_err(|e| e.to_string())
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
    fn canal_en_retard_aucune_regression_ni_remplacement_du_recu() -> Result<(), String> {
        use crate::mises_a_jour::tests::{cle, paquet_test};
        let racine = std::env::temp_dir().join(format!("accio-avance-{}", std::process::id()));
        let version = racine.join("active");
        let cache = racine.join("cache");
        std::fs::create_dir_all(&cache).unwrap();
        let cle = cle();
        let mut m = paquet_test(&version, b"local");
        m.source_mise_a_jour = Some("https://example.invalid/alpha".into());
        let json = serde_json::to_vec(&m).unwrap();
        let actif = lire_manifeste_signe(
            json.clone(),
            cle.sign(&json),
            cle.cles(),
            Origine::Installe,
            0,
            Version::default(),
            26100,
        )?;
        let interroger = |annonce: &super::super::Manifeste, alterer: bool| {
            let json = serde_json::to_vec(annonce).unwrap();
            let mut signature = cle.sign(&json);
            if alterer {
                signature[0] ^= 1;
            }
            recevoir(
                &cache,
                cle.cles(),
                (m.sequence, m.version),
                26100,
                Some((&actif, &version)),
                |_| panic!("Aucun téléchargement attendu"),
                |nom, _, cible| {
                    let octets = match nom {
                        "manifeste.json" => &json,
                        "manifeste.sig" => &signature,
                        _ => panic!("Aucun contenu à télécharger"),
                    };
                    cible.write_all(octets).map_err(|e| e.to_string())
                },
            )
        };
        let mut annonce = m.clone();
        annonce.version = Version(0, 1, 0);
        assert!(interroger(&annonce, false).is_err());
        annonce.sequence -= 1;
        assert_eq!(interroger(&annonce, false)?, version);
        assert!(interroger(&annonce, true).is_err());
        annonce.source_mise_a_jour = Some("https://example.invalid/autre".into());
        assert!(interroger(&annonce, false).is_err());
        // La même autorité signe les deux éditions. Une annonce plus récente,
        // même obligatoire, doit être refusée avant le premier fichier ou reçu.
        annonce.sequence = m.sequence + 1;
        annonce.version = Version(1, 0, 0);
        annonce.version_minimale = Some(annonce.version);
        assert!(interroger(&annonce, false).is_err());
        annonce.source_mise_a_jour = None;
        assert!(interroger(&annonce, false).is_err());
        assert_eq!(std::fs::read_dir(cache).unwrap().count(), 0);
        std::fs::remove_dir_all(racine).map_err(|e| e.to_string())
    }

    #[test]
    fn reception_verifie_la_signature_avant_le_contenu_et_publie_apres_le_dernier_controle() {
        let racine = std::env::temp_dir().join(format!("accio-reception-{}", std::process::id()));
        std::fs::create_dir(&racine).unwrap();
        let source = racine.join("source");
        let versions = racine.join("versions");
        std::fs::create_dir(&versions).unwrap();
        let m = crate::mises_a_jour::tests::paquet_test(&source, b"compagnon");
        let cle = crate::mises_a_jour::tests::cle();
        let publier = |m: &super::super::Manifeste| {
            let json = serde_json::to_vec(m).unwrap();
            std::fs::write(source.join("manifeste.sig"), cle.sign(&json)).unwrap();
            std::fs::write(source.join("manifeste.json"), json).unwrap();
        };
        publier(&m);
        let courant = super::super::verifier_paquet_avec_cle(
            &source,
            cle.cles(),
            Origine::Paquet,
            0,
            Version::default(),
            22000,
        )
        .unwrap();
        let mut demandes = Vec::new();
        let sans_changement = recevoir(
            &versions,
            cle.cles(),
            (m.sequence, m.version),
            22000,
            Some((&courant, &source)),
            |_| panic!("Paquet déjà installé"),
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
            let mut progression = Vec::new();
            let resultat = recevoir(
                &versions,
                cle.cles(),
                (minimum, Version::default()),
                22000,
                None,
                |pct| progression.push(pct),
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
            assert!(progression.windows(2).all(|p| p[0] < p[1]));
            assert_eq!(progression.last() == Some(&100), resultat.is_ok());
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
            cle.cles(),
            (0, Version::default()),
            22000,
            None,
            |pct| assert!(pct < 100),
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
