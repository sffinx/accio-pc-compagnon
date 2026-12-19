//! Les coordonnées sont celles de la vue du Bureau, sans conversion en pixels d’écran.
mod explorateur;
mod projection;

use crate::config_moteur::{chiffrer_compte, dechiffrer_machine, ecrire_atomique};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Duration;

type Position = [i32; 2];

#[derive(Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Clone)]
pub(crate) struct Ecran {
    pub id: String,
    pub cadre: [i32; 4],
    pub travail: [i32; 4],
    pub orientation: i32,
    pub dpi: [u32; 2],
    pub principal: bool,
}

#[derive(Serialize, Deserialize, PartialEq, Eq, Clone, Debug)]
struct Grille {
    automatique: bool,
    alignee: bool,
    mode: i32,
    taille: i32,
    pas: Position,
}

#[derive(Serialize, Deserialize, PartialEq, Eq, Clone)]
struct Bureau {
    ecrans: Vec<Ecran>,
    grille: Grille,
    positions: BTreeMap<String, Position>,
    // Noter la taille demandée avant modification pour la rendre après une panne.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    taille_temporaire: Option<i32>,
}

impl Bureau {
    fn compatible(&self, autre: &Self) -> bool {
        self.ecrans == autre.ecrans && self.grille == autre.grille
    }

    fn mouvements<'a>(&self, actuel: &'a Self) -> Result<Vec<(&'a str, Position)>, String> {
        if !self.compatible(actuel) || actuel.grille.automatique {
            return Err("La disposition des écrans ou la grille a changé".into());
        }
        let mut mouvements = Vec::new();
        let mut destinations = BTreeSet::new();
        for (id, &position) in &actuel.positions {
            // Les nouveaux éléments ne bougent pas. Ne jamais recréer une icône disparue.
            let cible = self.positions.get(id).copied().unwrap_or(position);
            if !destinations.insert(cible) {
                return Err("Un nouvel élément occupe un emplacement à restaurer".into());
            }
            if cible != position {
                mouvements.push((id.as_str(), cible));
            }
        }
        if mouvements.is_empty()
            && !self.positions.is_empty()
            && !actuel
                .positions
                .keys()
                .any(|id| self.positions.contains_key(id))
        {
            return Err("L’Explorateur n’a pas encore chargé les icônes".into());
        }
        Ok(mouvements)
    }
}

const ENTROPIE: &[u8] = b"Accio PC / bureau / v1";

fn lire(fichier: &Path) -> Result<Vec<Bureau>, String> {
    let donnees = match std::fs::read(fichier) {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.to_string()),
    };
    let clair = dechiffrer_machine(&donnees, ENTROPIE)?;
    serde_json::from_slice(&clair).map_err(|_| "Disposition enregistrée illisible".into())
}

fn ecrire(fichier: &Path, attentes: &[Bureau]) -> Result<(), String> {
    let clair = serde_json::to_vec(attentes).map_err(|e| e.to_string())?;
    let chiffre = chiffrer_compte(&clair, ENTROPIE)?;
    ecrire_atomique(fichier, &chiffre)
        .map_err(|_| "Enregistrement du bureau impossible".to_string())
}

fn ajouter(fichier: &Path, bureau: Bureau) -> Result<(), String> {
    let mut attentes = lire(fichier)?;
    // Un écran peut rester débranché pendant plusieurs sessions. Ne jamais
    // écraser sa disposition, ni celle d’une session interrompue.
    if bureau.grille.automatique || bureau.positions.is_empty() {
        return Ok(());
    }
    // La dernière référence est celle de cette session, y compris au retour
    // d’un des écrans d’une disposition encore en attente.
    if let Some(i) = attentes.iter().position(|b| b.compatible(&bureau)) {
        if i + 1 == attentes.len() {
            return Ok(());
        }
        let original = attentes.remove(i);
        attentes.push(original);
    } else {
        attentes.push(bureau);
    }
    ecrire(fichier, &attentes)
}

fn sauvegarder(fichier: &Path) -> Result<(), String> {
    // Avant l’ouverture de Windows il n’y a pas encore de bureau à sauvegarder.
    // SAFETY: fonction sans argument. Aucun accès au bureau sécurisé.
    if unsafe { windows::Win32::UI::WindowsAndMessaging::GetShellWindow() }.is_invalid() {
        return Ok(());
    }
    let bureau = explorateur::avec_bureau(|vue| {
        let releve = vue.lire()?;
        // Garder les identifiants Shell vivants jusqu’au second contrôle.
        // Relire les positions sans résoudre une deuxième fois tous les noms.
        let positions: Vec<_> = releve
            .bureau
            .positions
            .iter()
            .map(|(id, p)| (id.as_str(), *p))
            .collect();
        if !vue.confirmer(&releve, &positions)? {
            return Err("Disposition du bureau instable".into());
        }
        Ok(releve.bureau)
    })?;
    ajouter(fichier, bureau)
}

fn adapter(fichier: &Path) -> Result<(), String> {
    let mut attentes = lire(fichier)?;
    let Some(index) = attentes.len().checked_sub(1) else {
        return Ok(());
    };
    explorateur::avec_bureau(|vue| {
        let source = &attentes[index];
        let mut grille = vue.grille_session(None)?;
        if grille.automatique
            || grille.mode != source.grille.mode
            || grille.alignee != source.grille.alignee
        {
            return Ok(());
        }
        if let Some(t) = source.taille_temporaire
            && grille.taille == t
        {
            vue.redimensionner(source.grille.taille)?;
            grille = vue.grille_session(Some(source.grille.taille))?;
        }
        // Un changement de taille peut modifier le nombre de lignes par paliers.
        // Corriger l’estimation une fois en fonction de la grille effectivement obtenue.
        if source.grille.mode == 1
            && (16..=256).contains(&source.grille.taille)
            && grille.taille == source.grille.taille
        {
            // La géométrie suffit pour choisir une taille. Une seule énumération
            // COM complète après redimensionnement, même sur un bureau chargé.
            let mut estimation = Bureau {
                grille,
                ecrans: crate::ecran_virtuel::ecrans_du_bureau()?,
                positions: source.positions.clone(),
                taille_temporaire: None,
            };
            for _ in 0..2 {
                let taille = projection::taille(&attentes[index], &estimation)?;
                if taille == estimation.grille.taille {
                    break;
                }
                attentes[index].taille_temporaire = Some(taille);
                ecrire(fichier, &attentes)?;
                vue.redimensionner(taille)?;
                estimation.grille = vue.grille_session(Some(taille))?;
            }
        }
        let initial = &attentes[index];
        for essai in 0..3 {
            let r = vue.lire()?;
            if r.bureau.grille.automatique
                || r.bureau.grille.alignee != initial.grille.alignee
                || r.bureau.grille.mode != initial.grille.mode
            {
                return Err("Le réglage de la vue du bureau a changé".into());
            }
            let plan = match projection::plan(initial, &r.bureau) {
                Ok(p) => p,
                Err(e) => {
                    if initial.taille_temporaire == Some(r.bureau.grille.taille) {
                        vue.redimensionner(initial.grille.taille)?;
                    }
                    return Err(e);
                }
            };
            let changements: Vec<_> = plan
                .iter()
                .copied()
                .filter(|(id, p)| r.bureau.positions.get(*id) != Some(p))
                .collect();
            vue.placer(&r, &changements)?;
            // Vérifier après un rafraîchissement. Si le Shell déplace encore
            // des éléments, laisser la grille se stabiliser avant de recalculer.
            std::thread::sleep(explorateur::RAFRAICHISSEMENT);
            if vue.confirmer(&r, &plan)? {
                return Ok(());
            }
            if essai < 2 {
                vue.grille_stable()?;
            }
        }
        Err("Disposition de session non confirmée par Windows".into())
    })
}

fn restaurer(fichier: &Path) -> Result<(), String> {
    let mut attentes = lire(fichier)?;
    if attentes.is_empty() {
        return Ok(());
    }
    let index = explorateur::avec_bureau(|vue| {
        // L’Explorateur peut encore déplacer les icônes après le retour de la résolution.
        // Attendre deux lectures identiques avant et après le placement groupé.
        let grille = vue.grille_stable()?;
        if let Some(initial) = attentes.last()
            && initial.taille_temporaire == Some(grille.taille)
            && initial.grille.mode == grille.mode
        {
            vue.redimensionner(initial.grille.taille)?;
            vue.grille_stable()?;
        }
        let mut precedent = vue.lire()?.bureau;
        let index = attentes
            .iter()
            .position(|b| b.compatible(&precedent))
            .ok_or("En attente des écrans d’origine")?;
        let initial = &attentes[index];
        let mut erreur = "Disposition du bureau instable".to_owned();
        for _ in 0..5 {
            std::thread::sleep(Duration::from_millis(100));
            let releve = vue.lire()?;
            if !initial.compatible(&releve.bureau) {
                return Err("Configuration du bureau différente".into());
            }
            if precedent == releve.bureau {
                match initial.mouvements(&releve.bureau) {
                    Ok(m) if m.is_empty() => return Ok(index),
                    Ok(m) => {
                        vue.placer(&releve, &m)?;
                        erreur = "Positions non confirmées par l’Explorateur".into();
                    }
                    Err(e) => return Err(e),
                }
            }
            precedent = releve.bureau;
        }
        Err(erreur)
    })?;
    attentes.remove(index);
    if !attentes.is_empty() {
        ecrire(fichier, &attentes)?;
        return Err("Une autre disposition reste à restaurer".into());
    }
    std::fs::remove_file(fichier).map_err(|e| e.to_string())
}

/// Exécuté uniquement sous le compte de l’Explorateur. Aucun chemin ni nom
/// d’icône ne transite par le service ou les diagnostics.
pub fn traiter(action: &[String]) -> Result<(), String> {
    use windows::Win32::System::RemoteDesktop::WTSGetActiveConsoleSessionId;
    use windows::Win32::UI::Shell::FOLDERID_LocalAppData;
    // SAFETY: fonction sans argument.
    let session = unsafe { WTSGetActiveConsoleSessionId() };
    if session == u32::MAX
        || session == 0
        || session != crate::canal::session_du_processus()
        || crate::canal::sid_du_processus().is_none_or(|sid| sid == "S-1-5-18")
    {
        return Err("Bureau interactif requis".into());
    }
    let dossier =
        crate::installation_windows::dossiers::connu(&FOLDERID_LocalAppData)?.join("Accio PC");
    let fichier = dossier.join("bureau-v1.dpapi");
    std::fs::create_dir_all(&dossier).map_err(|e| e.to_string())?;
    let verrou = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dossier.join("bureau.lock"))
        .map_err(|e| e.to_string())?;
    verrou
        .try_lock()
        .map_err(|_| "Disposition du bureau en cours de traitement")?;
    match action {
        [a] if a == "memoriser" => sauvegarder(&fichier),
        [a] if a == "adapter" => adapter(&fichier),
        [a] if a == "restaurer" => restaurer(&fichier),
        _ => Err("Opération du bureau inconnue".into()),
    }
}

fn temoin(dossier: &Path, sid: &str) -> std::path::PathBuf {
    // Aucun identifiant personnel lisible dans le répertoire commun.
    let empreinte = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, sid.as_bytes());
    use base64::Engine;
    let nom = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(empreinte.as_ref());
    dossier.join(format!("bureau-{nom}.attente"))
}

/// Le moteur tourne sous SYSTEM. L’Explorateur, lui, appartient à l’utilisateur.
/// Le témoin est créé AVANT la copie pour survivre à une interruption brutale.
fn executer(dossier: &Path, action: &str) -> Result<(), String> {
    use windows::Win32::{
        Foundation::{CloseHandle, HANDLE},
        System::RemoteDesktop::{WTSGetActiveConsoleSessionId, WTSQueryUserToken},
    };
    if crate::canal::sid_du_processus().as_deref() != Some("S-1-5-18") {
        return traiter(&[action.into()]);
    }
    // SAFETY: fonction sans argument.
    let session = unsafe { WTSGetActiveConsoleSessionId() };
    let mut jeton = HANDLE::default();
    // SAFETY: le handle de sortie appartient à cette fonction et est fermé après l’appel.
    if let Err(e) = unsafe { WTSQueryUserToken(session, &mut jeton) } {
        if e.code() == windows::Win32::Foundation::ERROR_NO_TOKEN.to_hresult() {
            // Avant l’ouverture de session, conserver tout témoin pour le retour du compte.
            return Ok(());
        }
        return Err(format!("Compte de la console inaccessible : {e}"));
    }
    let resultat = (|| {
        let sid = crate::canal::sid_du_jeton(jeton).ok_or("Compte de la console indisponible")?;
        let chemin = temoin(dossier, &sid);
        if action == "memoriser" {
            ecrire_atomique(&chemin, b"1").map_err(|_| "Suivi du bureau impossible")?;
        } else if !chemin.try_exists().map_err(|e| e.to_string())? {
            return Ok(());
        }
        crate::service::lancer_aide_avec_profil(
            jeton,
            &format!("disposition-icones {action}"),
            5000,
            true,
        )?;
        if action == "restaurer" {
            std::fs::remove_file(chemin).map_err(|e| e.to_string())?;
        }
        Ok(())
    })();
    // SAFETY: jeton ouvert ci-dessus.
    let _ = unsafe { CloseHandle(jeton) };
    resultat
}

pub fn memoriser(dossier: &Path) -> Result<(), String> {
    executer(dossier, "memoriser")
}
pub fn adapter_session(dossier: &Path) -> Result<(), String> {
    executer(dossier, "adapter")
}
pub fn retablir(dossier: &Path) -> Result<(), String> {
    executer(dossier, "restaurer")
}

/// Reprise après redémarrage, arrivée tardive de l’Explorateur ou reconnexion d’un écran.
/// Même verrou que le moteur, jamais pendant une session ou une rotation.
/// Vrai si le moteur termine encore une opération sur les écrans.
pub(crate) fn reprendre(profil: &Path) -> Result<bool, String> {
    let dossier = crate::ecran_session::dossier()?;
    if crate::ecran_session::lire_session(&dossier).active {
        return Ok(false);
    }
    let Some(sid) = crate::canal::sid_console() else {
        return Ok(false);
    };
    if !temoin(&dossier, &sid)
        .try_exists()
        .map_err(|e| e.to_string())?
    {
        return Ok(false);
    }
    let verrou = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(profil.join("accio-session.lock"))
        .map_err(|e| e.to_string())?;
    match verrou.try_lock() {
        Ok(()) => (),
        Err(std::fs::TryLockError::WouldBlock) => return Ok(true),
        Err(std::fs::TryLockError::Error(e)) => return Err(e.to_string()),
    }
    if crate::ecran_session::lire_session(&dossier).active || crate::ecran_virtuel::virtuel_actif()?
    {
        return Ok(true);
    }
    retablir(&dossier).map(|()| false)
}

#[cfg(test)]
mod tests;
