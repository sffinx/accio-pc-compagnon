//! Adaptateur du canal authentifié de la session système. Pas de données de démonstration.
use crate::contrat::*;
use crate::liaison::Interface;
use crate::preferences;
use accio_pc::canal::Client;
use accio_pc_protocole::ecran::{Image, Qualite};
use serde_json::{Value, json};
use slint::ComponentHandle;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

fn texte(v: &Value) -> String {
    v.as_str().unwrap_or_default().into()
}

fn initial() -> EtatApp {
    EtatApp {
        licence: Licence::default(),
        mesures_mobile: None,
        pc: EtatPc::Demarrage,
        nom_pc: String::new(),
        session: None,
        appareils: Vec::new(),
        acces: Acces::Desactive,
        association: None,
        maj: Maj {
            version: String::new(),
            etat: EtatMaj::Recherche,
            nouvelle: None,
            progression: 0.0,
            obligatoire: false,
        },
        reglages: Reglages {
            demarrer_avec_windows: false,
            icone_notification: true,
            apparence: Apparence::Sombre,
            ecran: Choix::default(),
            qualite: Choix::default(),
            maj_auto: false,
            protection: None,
            motif_protection: String::new(),
        },
    }
}

fn actualiser(e: &mut EtatApp, v: &Value) -> Result<(), String> {
    e.licence = if v["licence"].is_null() {
        Licence::default()
    } else {
        serde_json::from_value(v["licence"].clone()).map_err(|_| "État de licence illisible.")?
    };
    e.mesures_mobile = serde_json::from_value(v["mesures_mobile"].clone()).unwrap_or_default();
    let session = &v["session"];
    let active = session["active"]
        .as_bool()
        .ok_or("État de session inconnu.")?;
    e.session = session["appareil"]
        .as_str()
        .filter(|_| active)
        .map(str::to_owned);
    e.nom_pc = texte(&v["pc"]["nom"]);
    e.pc = match v["moteur"]["etat"].as_str() {
        _ if active => EtatPc::Session,
        Some("pret") => EtatPc::Pret,
        Some("pause") => EtatPc::Pause,
        Some("suspension") => EtatPc::Demarrage,
        Some("en_session") => EtatPc::Session,
        Some("demarrage" | "arrete") => EtatPc::Demarrage,
        _ => EtatPc::Indisponible,
    };
    let a = &v["acces"];
    let compte = texte(&a["compte"]);
    let echeance = a["expiration"].as_u64().unwrap_or_default();
    e.acces = match a["etat"].as_str() {
        Some("actif") => Acces::Actif { compte, echeance },
        Some("demarrage" | "approbation-requise") => Acces::Connexion,
        Some("connexion-requise") if !compte.is_empty() => Acces::AReconnecter { compte, echeance },
        Some("indisponible") if !compte.is_empty() => Acces::SansInternet { compte, echeance },
        _ => Acces::Desactive,
    };
    e.appareils = v["appareils"]
        .as_array()
        .ok_or("Appareils indisponibles.")?
        .iter()
        .map(|p| {
            let nom = texte(&p["nom"]);
            let connexion = if e.session.as_ref() == Some(&nom) {
                Connexion::Session
            } else {
                p["derniere_connexion"]
                    .as_u64()
                    .filter(|n| *n > 0)
                    .map(Connexion::Vu)
                    .unwrap_or(Connexion::Jamais)
            };
            Appareil {
                id: texte(&p["id"]),
                tablette: p["tablette"]
                    .as_bool()
                    .unwrap_or_else(|| nom.starts_with("iPad")),
                nom,
                connexion,
                appli_trop_ancienne: false,
            }
        })
        .collect();
    if let Some(association) = &mut e.association {
        let etat = &v["association"];
        association.etape = match etat["etat"].as_str() {
            Some("appaire") => {
                association.appareil = texte(&etat["appareil"]);
                EtapeAssociation::Reussie
            }
            Some("bloquee") => EtapeAssociation::Bloquee,
            Some("refusee") => EtapeAssociation::Impossible,
            Some("aucune") if association.etape == EtapeAssociation::Impossible => {
                EtapeAssociation::Impossible
            }
            Some("expiree" | "aucune") => EtapeAssociation::Expiree,
            _ => association.etape,
        };
        if association.etape != EtapeAssociation::Attente {
            association.qr_svg.clear();
            association.code.clear();
        }
    }
    let r = &v["reglages"];
    // Le service est partagé. Seul le compte connaît son inscription dans Windows.
    e.reglages.maj_auto = r["mises_a_jour_auto"].as_bool() == Some(true);
    if let Some(valeur) = r.get("image") {
        let image: Image =
            serde_json::from_value(valeur.clone()).map_err(|_| "Réglages d’image invalides.")?;
        let mut options = vec!["À la taille de l’appareil".into()];
        if image.ecran_pc || v["ecran"]["definition_pc"].is_string() {
            options.push("Comme l’écran du PC".into());
        }
        e.reglages.ecran = Choix {
            options,
            index: usize::from(image.ecran_pc),
        };
        e.reglages.qualite = Choix {
            options: vec![
                "Automatique".into(),
                "1080p".into(),
                "1440p".into(),
                "4K".into(),
            ],
            index: Qualite::TOUS
                .iter()
                .position(|q| *q == image.qualite)
                .ok_or("Qualité indisponible.")?,
        };
    } else {
        e.reglages.ecran = Choix::default();
        e.reglages.qualite = Choix::default();
    }
    if let Some(m) = v["mise_a_jour"].as_object() {
        e.maj.version = m
            .get("version")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .into();
        e.maj.obligatoire = m.get("obligatoire").and_then(Value::as_bool) == Some(true);
        e.maj.nouvelle = m.get("nouvelle").and_then(Value::as_str).map(str::to_owned);
        e.maj.progression = 0.0;
        e.maj.etat = if m.get("installation") == Some(&Value::Bool(true)) {
            EtatMaj::Installation
        } else if m.get("erreur") == Some(&Value::Bool(true)) {
            EtatMaj::Erreur
        } else if m.get("preparation") == Some(&Value::Bool(true)) {
            match m
                .get("pourcentage")
                .and_then(Value::as_u64)
                .filter(|p| *p <= 100)
            {
                Some(p) => {
                    e.maj.progression = p as f32 / 100.0;
                    EtatMaj::Telechargement
                }
                None => EtatMaj::Recherche,
            }
        } else if e.maj.etat == EtatMaj::Installation
            && e.pc == EtatPc::Demarrage
            && !e.maj.obligatoire
            && e.maj.nouvelle.is_none()
            && m.get("sequence_compte")
                .and_then(Value::as_u64)
                .is_some_and(|n| n > 0)
        {
            // Le reçu peut être validé avant le démarrage du moteur. Le bureau
            // doit encore attendre « prêt » ou « pause » pour passer le relais.
            EtatMaj::Installation
        } else if e.maj.nouvelle.is_none() {
            EtatMaj::AJour
        } else if e.pc == EtatPc::Session {
            EtatMaj::ApresSession
        } else {
            EtatMaj::Disponible
        };
    }
    Ok(())
}

pub fn connecter() -> Result<(Client, String), String> {
    let delai = Duration::from_secs(5);
    let client = Client::connecter(delai)?;
    let bonjour = client.recevoir(delai)?.ok_or("Le service ne répond pas.")?;
    client.negocier(&bonjour, &accio_pc_protocole::Offre::socle(), delai)?;
    Ok((client, texte(&bonjour["version"])))
}

// Une liste absente ou reçue pendant le démarrage ne prouve pas que le compte est vide.
// Dans ce cas, l’assistant ouvre simplement le bureau et ne crée pas de code.
fn proposer_association(v: &Value) -> bool {
    v["id"] == 1
        && v["ok"] == true
        && v["donnees"]["moteur"]["etat"] == "pret"
        && v["donnees"]["session"]["active"] == false
        && v["donnees"]["mise_a_jour"]["obligatoire"] == false
        && (v["donnees"]["licence"].is_null() || v["donnees"]["licence"]["autorise"] == true)
        && v["donnees"]["appareils"]
            .as_array()
            .is_some_and(Vec::is_empty)
}

pub(crate) fn session_installation() -> Result<Option<String>, String> {
    let (client, _) = connecter()?;
    let v = demander(&client, &mut initial(), "etat", json!({}))?;
    match v["session"]["active"].as_bool() {
        Some(false) => Ok(None),
        Some(true) => Ok(Some(
            v["session"]["appareil"]
                .as_str()
                .filter(|n| !n.trim().is_empty())
                .unwrap_or("un appareil")
                .to_owned(),
        )),
        None => Err("Impossible de vérifier la session.".into()),
    }
}

fn suite_installation(v: &Value, premier_appareil: bool) -> &'static str {
    let d = &v["donnees"];
    if v["id"] == 1
        && v["ok"] == true
        && d["session"]["active"] == false
        && d["mise_a_jour"]["obligatoire"] == false
        && d["licence"]["autorise"] == false
        && d["licence"]["etat"] == "initiale"
    {
        "activation"
    } else if premier_appareil && proposer_association(v) {
        "premier-appareil"
    } else {
        "termine"
    }
}

pub(crate) fn fin_installation(premier_appareil: bool) -> &'static str {
    let Ok((client, _)) = connecter() else {
        return "termine";
    };
    if client
        .envoyer(&json!({"id":1,"demande":"etat","parametres":{}}))
        .is_ok()
        && let Ok(Some(v)) = client.recevoir(Duration::from_secs(2))
    {
        return suite_installation(&v, premier_appareil);
    }
    "termine"
}

fn demander(
    client: &Client,
    etat: &mut EtatApp,
    nom: &str,
    params: Value,
) -> Result<Value, String> {
    client.envoyer(&json!({"id":1, "demande":nom, "parametres":params}))?;
    let debut = Instant::now();
    while debut.elapsed() < Duration::from_secs(60) {
        let Some(v) = client.recevoir(Duration::from_secs(1))? else {
            continue;
        };
        if v["evenement"] == "etat" {
            actualiser(etat, &v)?;
            continue;
        }
        if v["id"] == 1 {
            if v["ok"] != true {
                return Err("Commande refusée par le service.".into());
            }
            return Ok(v["donnees"].clone());
        }
    }
    Err("Délai du service dépassé.".into())
}

// Seul un clic sur « Activer » ou « Prolonger » ouvre le navigateur.
// Le lien à usage unique reste dans le fil du canal et ne passe jamais dans la vue.
fn lien_autorise(lien: &str) -> bool {
    lien.strip_prefix("https://login.tailscale.com/a/")
        .is_some_and(|jeton| {
            !jeton.is_empty()
                && jeton
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        })
}

pub(crate) fn ouvrir_destination(cible: &str) -> Result<(), String> {
    use windows::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    use windows::core::{HSTRING, PCWSTR, w};
    // SÛRETÉ : action fixe et chaîne UTF-16 vivante pendant l’appel.
    let resultat = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &HSTRING::from(cible),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    (resultat.0 as isize > 32)
        .then_some(())
        .ok_or_else(|| "Ouverture impossible.".into())
}

fn acces(client: &Client, etat: &mut EtatApp, prolonger: bool) -> Result<(), String> {
    let v = demander(client, etat, "etat", json!({}))?;
    actualiser(etat, &v)?;
    if etat.maj.obligatoire {
        return Err("Mise à jour nécessaire.".into());
    }
    let ancien = texte(&v["acces"]["lien"]);
    if !prolonger && !ancien.is_empty() {
        if !lien_autorise(&ancien) {
            return Err("Adresse de connexion refusée.".into());
        }
        return ouvrir_destination(&ancien);
    }
    let op = if prolonger {
        "acces.prolonger"
    } else {
        "acces.connexion"
    };
    demander(client, etat, op, json!({}))?;
    // Le pont attend lui-même jusqu’à 12 s. Relire une fois pour couvrir l’événement
    // qui aurait précédé l’accusé de réception, puis écouter le canal abonné.
    let mut v = demander(client, etat, "etat", json!({}))?;
    let debut = Instant::now();
    loop {
        actualiser(etat, &v)?;
        if etat.maj.obligatoire {
            return Err("Mise à jour nécessaire.".into());
        }
        let lien = texte(&v["acces"]["lien"]);
        if !lien.is_empty() && lien != ancien {
            if !lien_autorise(&lien) {
                return Err("Adresse de connexion refusée.".into());
            }
            return ouvrir_destination(&lien);
        }
        let reste = Duration::from_secs(15).saturating_sub(debut.elapsed());
        if reste.is_zero() {
            return Err("Lien indisponible.".into());
        }
        v = client
            .recevoir(reste)?
            .filter(|m| m["evenement"] == "etat")
            .ok_or("Lien indisponible.")?;
    }
}

fn montrer_rapport(reponse: &Value) -> Result<(), String> {
    use std::path::Path;
    let produit = Path::new(reponse["chemin"].as_str().ok_or("Rapport absent.")?);
    let nom = produit
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| {
            s.starts_with("diagnostic-")
                && s.ends_with(".txt")
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
        })
        .ok_or("Rapport inconnu.")?;
    // Le service crée une copie avec le jeton de l’utilisateur. Ne jamais ouvrir
    // directement une adresse ou une commande reçue sur le canal.
    let dossier = std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or("Profil introuvable.")?
        .join("Accio PC")
        .join("Diagnostics");
    if !dossier.join(nom).is_file() {
        return Err("Copie du rapport absente.".into());
    }
    ouvrir_destination(dossier.to_str().ok_or("Dossier inaccessible.")?)
}

fn etat_politique(client: &Client, e: &mut EtatApp) -> Option<bool> {
    e.reglages.motif_protection.clear();
    if !preferences::maintenance_disponible() {
        e.reglages.motif_protection = "Installation complète requise".into();
        return None;
    }
    e.reglages.motif_protection = match demander(client, e, "reglages.politique", json!({})) {
        Ok(Value::Bool(active)) => return Some(active),
        Ok(Value::Null) => match accio_pc::installation_windows::mode_sac() {
            Some(0) => "Smart App Control désactivé",
            Some(1) => "Smart App Control actif",
            Some(2) => "Mode Évaluation actif. Les règles de la version alpha sont indisponibles.",
            _ => "État de Smart App Control inconnu",
        },
        _ => "Vérification impossible",
    }
    .into();
    None
}

// Le canal abonné peut annoncer la restauration du bureau avant ou après la réponse.
// Une perte de connexion ne constitue jamais une confirmation de fin.
fn preparer_sortie(
    e: &mut EtatApp,
    en_session: bool,
    appareil: &str,
    mut requete: impl FnMut(&mut EtatApp, &str) -> Result<Value, String>,
) -> Result<(), String> {
    let v = requete(e, "etat")?;
    actualiser(e, &v)?;
    if e.maj.etat == EtatMaj::Installation {
        return Err("Mise à jour en cours.".into());
    }
    if e.pc != EtatPc::Session {
        return Ok(());
    }
    if !en_session || e.session.as_deref().unwrap_or_default() != appareil {
        return Err("La session a changé.".into());
    }
    requete(e, "session.terminer")?;
    let v = requete(e, "etat")?;
    actualiser(e, &v)
}

fn attendre_fin(
    e: &mut EtatApp,
    appareil: &str,
    mut recevoir: impl FnMut(Duration) -> Result<Option<Value>, String>,
) -> Result<(), String> {
    let debut = Instant::now();
    while e.pc == EtatPc::Session {
        if e.session.as_deref().unwrap_or_default() != appareil {
            return Err("Une autre session est en cours.".into());
        }
        let reste = Duration::from_secs(30).saturating_sub(debut.elapsed());
        if reste.is_zero() {
            return Err("Fin de session non confirmée.".into());
        }
        let v = recevoir(reste)?
            .filter(|m| m["evenement"] == "etat")
            .ok_or("Fin de session non confirmée.")?;
        actualiser(e, &v)?;
    }
    Ok(())
}

// Une demande refusée ou incomplète doit remplacer le code précédent, même si
// le service n’envoie pas d’événement d’état après l’échec.
fn code_association(reponse: Option<&Value>) -> Association {
    let mut nouveau = Association {
        etape: EtapeAssociation::Impossible,
        qr_svg: String::new(),
        code: String::new(),
        expire_a: 0,
        appareil: String::new(),
    };
    if let Some(v) = reponse
        && let Some(expiration) = v["expire_a"].as_u64()
        && let Some(code) = v["code"].as_str().filter(|s| !s.is_empty())
        && let Some(qr) = v["qr_svg"].as_str().filter(|s| !s.is_empty())
    {
        nouveau.etape = EtapeAssociation::Attente;
        nouveau.code = code.into();
        nouveau.qr_svg = qr.into();
        nouveau.expire_a = expiration;
    }
    nouveau
}

fn commande(client: &Client, e: &mut EtatApp, c: Commande) -> Result<Option<Bref>, String> {
    use Commande::*;
    if !e.autorise(&c) {
        return Err("Mise à jour nécessaire.".into());
    }
    let mut retour = None;
    let (nom, params) = match c {
        ActiverLicence(code) => ("licence.activer", json!({"code":code.0})),
        ActiverAcces | ProlongerAcces => {
            acces(client, e, matches!(c, ProlongerAcces))?;
            return Ok(None);
        }
        EnvoyerRapport => {
            let fichier = demander(client, e, "diagnostic.creer", json!({}))?;
            montrer_rapport(&fichier)?;
            return Ok(Some(Bref::RapportEnvoye));
        }
        PageOuverte(Page::Association) | NouveauCode => {
            let reponse = demander(client, e, "association.demarrer", json!({}));
            e.association = Some(code_association(reponse.as_ref().ok()));
            return Ok(None);
        }
        PageOuverte(page) => {
            // Quitter l’association avant tout autre accès au service ou au registre.
            if e.association.take().is_some() {
                demander(client, e, "association.annuler", json!({}))?;
            }
            if matches!(page, Page::Reglages) {
                e.reglages.protection = etat_politique(client, e);
                if preferences::maintenance_disponible() {
                    e.reglages.demarrer_avec_windows = preferences::demarrage_actif()?;
                }
            }
            return Ok(None);
        }
        RenommerPc(nom) => ("reglages.ecrire", json!({"cle":"nom_pc","valeur":nom})),
        RenommerAppareil { id, nom } => (
            "reglages.ecrire",
            json!({"cle":"nom_appareil","id":id,"valeur":nom}),
        ),
        RetirerAppareil { id } => {
            let appareil = e
                .appareils
                .iter()
                .find(|p| p.id == id)
                .ok_or("Appareil inconnu.")?;
            retour = Some(Bref::AppareilRetire(appareil.nom.clone()));
            ("appareils.retirer", json!({"id":id}))
        }
        TerminerSession => ("session.terminer", json!({})),
        Quitter {
            en_session,
            appareil,
        } => {
            preparer_sortie(e, en_session, &appareil, |etat, nom| {
                demander(client, etat, nom, json!({}))
            })?;
            attendre_fin(e, &appareil, |reste| client.recevoir(reste))?;
            slint::quit_event_loop().map_err(|e| e.to_string())?;
            return Ok(None);
        }
        MettreEnPause if e.pc == EtatPc::Pret => {
            ("reglages.ecrire", json!({"cle":"pause","valeur":true}))
        }
        Reprendre if e.pc == EtatPc::Pause => {
            ("reglages.ecrire", json!({"cle":"pause","valeur":false}))
        }
        Reinitialiser { garder } => {
            let appareils: Vec<_> = e.appareils.iter().map(|a| a.id.clone()).collect();
            let precedent = preferences::demarrage(true)?;
            if let Err(erreur) = demander(
                client,
                e,
                "reglages.reinitialiser",
                json!({"garder":garder,"appareils":appareils}),
            ) {
                preferences::demarrage(precedent)?;
                e.reglages.demarrer_avec_windows = precedent;
                return Err(erreur);
            }
            e.reglages.demarrer_avec_windows = true;
            preferences::enregistrer("Icone", 1)?;
            e.reglages.icone_notification = true;
            preferences::enregistrer("Apparence", 1)?;
            e.reglages.apparence = Apparence::Sombre;
            return Ok(Some(Bref::Reinitialise));
        }
        RechercherMaj => ("mise_a_jour.rechercher", json!({})),
        InstallerMaj => ("mise_a_jour.installer", json!({})),
        DeconnecterAcces => ("acces.deconnexion", json!({})),
        Reglage(ReglageModifie::DemarrerAvecWindows(v)) => {
            let precedent = preferences::demarrage(v)?;
            if let Err(erreur) = demander(
                client,
                e,
                "reglages.ecrire",
                json!({"cle":"demarrage_avec_windows","valeur":v}),
            ) {
                preferences::demarrage(precedent)?;
                e.reglages.demarrer_avec_windows = precedent;
                return Err(erreur);
            }
            e.reglages.demarrer_avec_windows = v;
            return Ok(None);
        }
        Reglage(ReglageModifie::Protection(v)) => {
            e.reglages.protection = None;
            let resultat = preferences::politique(v);
            e.reglages.protection = etat_politique(client, e);
            resultat?;
            if e.reglages.protection != Some(v) {
                return Err("Modification de la politique non confirmée.".into());
            }
            return Ok(None);
        }
        Reglage(ReglageModifie::Ecran(i)) if i < e.reglages.ecran.options.len() => {
            ("reglages.ecrire", json!({"cle":"ecran_pc","valeur":i == 1}))
        }
        Reglage(ReglageModifie::Qualite(i)) if i < e.reglages.qualite.options.len() => (
            "reglages.ecrire",
            json!({"cle":"qualite","valeur":Qualite::TOUS.get(i).ok_or("Qualité inconnue.")?}),
        ),
        Reglage(ReglageModifie::MajAuto(v)) => (
            "reglages.ecrire",
            json!({"cle":"mises_a_jour_auto","valeur":v}),
        ),
        Reglage(ReglageModifie::IconeNotification(v)) => {
            preferences::enregistrer("Icone", u32::from(v))?;
            e.reglages.icone_notification = v;
            return Ok(None);
        }
        Reglage(ReglageModifie::Apparence(a)) => {
            preferences::enregistrer(
                "Apparence",
                match a {
                    Apparence::Systeme => 0,
                    Apparence::Sombre => 1,
                    Apparence::Clair => 2,
                },
            )?;
            e.reglages.apparence = a;
            return Ok(None);
        }
        Desinstaller if e.session.is_none() && e.pc != EtatPc::Session => {
            // L’assistant ferme le bureau seulement après une opération système réussie.
            preferences::maintenance(true)?;
            return Ok(None);
        }
        Reparer if e.session.is_none() && e.pc != EtatPc::Session => {
            retour = Some(Bref::Repare);
            ("reparer", json!({}))
        }
        _ => return Err("Fonction indisponible sur ce service.".into()),
    };
    let image =
        nom == "reglages.ecrire" && matches!(params["cle"].as_str(), Some("ecran_pc" | "qualite"));
    let reponse = demander(client, e, nom, params)?;
    if nom == "mise_a_jour.installer" {
        // La réponse authentifiée peut précéder l’événement d’état.
        e.maj.etat = EtatMaj::Installation;
        e.maj.progression = 0.0;
    }
    if nom == "reparer" {
        if reponse.get("modifie") == Some(&Value::Bool(false)) {
            retour = Some(Bref::AucuneReparation);
        } else if reponse.get("redemarrage") == Some(&Value::Bool(true)) {
            retour = Some(Bref::RedemarrageDemande);
        }
    }
    if nom == "reglages.ecrire" {
        // L’événement d’état peut précéder ou suivre l’accusé de réception.
        let v = demander(client, e, "etat", json!({}))?;
        actualiser(e, &v)?;
        if image {
            retour = Some(Bref::ImageEnregistree);
        }
    }
    Ok(retour)
}

type NotificationUi = (Box<EtatApp>, Option<Bref>);

// L’indication de Windows ne remplace jamais une requête HTTPS. Elle sert seulement
// à relancer une recherche déjà en échec, une fois la connectivité rétablie.
fn connectivite() -> Option<bool> {
    use windows::Win32::NetworkManagement::IpHelper::GetNetworkConnectivityHint;
    use windows::Win32::Networking::WinSock::{
        NL_NETWORK_CONNECTIVITY_HINT, NetworkConnectivityLevelHintInternetAccess,
        NetworkConnectivityLevelHintLocalAccess, NetworkConnectivityLevelHintNone,
    };
    let mut information = NL_NETWORK_CONNECTIVITY_HINT::default();
    // SÛRETÉ : le tampon est initialisé, fourni en écriture et valide pendant tout l’appel.
    unsafe { GetNetworkConnectivityHint(&mut information) }
        .ok()
        .ok()?;
    let niveau = information.ConnectivityLevel;
    if niveau == NetworkConnectivityLevelHintInternetAccess {
        Some(true)
    } else if niveau == NetworkConnectivityLevelHintNone
        || niveau == NetworkConnectivityLevelHintLocalAccess
    {
        Some(false)
    } else {
        None
    }
}

fn reprendre_recherche(e: &mut EtatApp, internet: Option<bool>) -> bool {
    if !matches!(e.maj.etat, EtatMaj::Erreur | EtatMaj::HorsLigne)
        || e.maj.nouvelle.is_some()
        || e.maj.version.is_empty()
        || e.pc == EtatPc::Session
        || e.session.is_some()
    {
        return false;
    }
    if internet == Some(false) {
        e.maj.etat = EtatMaj::HorsLigne;
    } else if internet == Some(true) && e.maj.etat == EtatMaj::HorsLigne {
        e.maj.etat = EtatMaj::Recherche;
        return true;
    }
    false
}

// Le gestionnaire Windows dispose de 30 s pour arrêter le service et 30 s pour le démarrer.
// Ce délai ne couvre que la coupure du canal, jamais le téléchargement ou le clic seul.
const DELAI_BASCULE: Duration = Duration::from_secs(60);

fn canal_interrompu(e: &mut EtatApp, depuis: &mut Option<Instant>, maintenant: Instant) -> bool {
    e.association = None;
    e.session = None;
    e.mesures_mobile = None;
    if e.maj.etat == EtatMaj::Installation {
        if maintenant.duration_since(*depuis.get_or_insert(maintenant)) < DELAI_BASCULE {
            e.pc = EtatPc::Demarrage;
            return true;
        }
        e.maj.etat = EtatMaj::Erreur;
    }
    *depuis = None;
    e.pc = EtatPc::Indisponible;
    false
}

fn suivre(
    entree: Receiver<Commande>,
    sortie: SyncSender<NotificationUi>,
    masquee: Arc<AtomicBool>,
    erreur_compte: bool,
) {
    let mut examinee = None;
    let mut rupture = None;
    let mut verifier = |v: &Value, etat: &EtatApp, bref: &mut Option<Bref>| {
        if erreur_compte || etat.association.is_some() {
            return false;
        }
        match crate::synchronisation::proposer(v, &mut examinee, masquee.load(Ordering::Relaxed)) {
            Ok(true) => slint::quit_event_loop().is_ok(),
            Ok(false) => false,
            Err(_) => {
                *bref = Some(Bref::MajImpossible);
                false
            }
        }
    };
    let mut etat = initial();
    preferences::lire(&mut etat.reglages);
    if preferences::maintenance_disponible()
        && let Ok(actif) = preferences::demarrage_actif()
    {
        etat.reglages.demarrer_avec_windows = actif;
    }
    loop {
        if let Ok((client, version)) = connecter() {
            etat.maj.version = version;
            let connection = (|| -> Result<(), String> {
                demander(&client, &mut etat, "abonner", json!({}))?;
                let v = demander(&client, &mut etat, "etat", json!({}))?;
                actualiser(&mut etat, &v)?;
                // Un nouvel état complet fait autorité, y compris après un retour arrière.
                rupture = None;
                let mut bref = None;
                let mut prochaine_verification = Instant::now();
                if verifier(&v, &etat, &mut bref) {
                    return Ok(());
                }
                loop {
                    if sortie.send((Box::new(etat.clone()), bref.take())).is_err() {
                        return Ok(());
                    }
                    loop {
                        match entree.try_recv() {
                            Ok(c) => {
                                let refus = match &c {
                                    Commande::Reinitialiser { .. } => {
                                        Bref::ReinitialisationIncomplete
                                    }
                                    Commande::EnvoyerRapport => Bref::RapportImpossible,
                                    Commande::Reparer => Bref::ReparationImpossible,
                                    Commande::TerminerSession | Commande::Quitter { .. } => {
                                        Bref::FinImpossible
                                    }
                                    Commande::ActiverAcces
                                    | Commande::ProlongerAcces
                                    | Commande::DeconnecterAcces => Bref::AccesImpossible,
                                    Commande::RechercherMaj | Commande::InstallerMaj => {
                                        Bref::MajImpossible
                                    }
                                    Commande::ActiverLicence(_) => Bref::LicenceImpossible,
                                    _ => Bref::ReglageImpossible,
                                };
                                match commande(&client, &mut etat, c) {
                                    Ok(b) => bref = b,
                                    Err(_) => bref = Some(refus),
                                }
                                break;
                            }
                            Err(mpsc::TryRecvError::Disconnected) => return Ok(()),
                            Err(mpsc::TryRecvError::Empty) => (),
                        }
                        if matches!(etat.maj.etat, EtatMaj::Erreur | EtatMaj::HorsLigne)
                            && Instant::now() >= prochaine_verification
                        {
                            prochaine_verification = Instant::now() + Duration::from_secs(3);
                            let avant = etat.maj.etat;
                            if reprendre_recherche(&mut etat, connectivite())
                                && commande(&client, &mut etat, Commande::RechercherMaj).is_err()
                            {
                                etat.maj.etat = EtatMaj::Erreur;
                            }
                            if etat.maj.etat != avant {
                                break;
                            }
                        }
                        if let Some(v) = client.recevoir(Duration::from_millis(100))?
                            && v["evenement"] == "etat"
                        {
                            let en_attente = etat.maj.etat == EtatMaj::HorsLigne;
                            actualiser(&mut etat, &v)?;
                            if en_attente
                                && etat.maj.etat == EtatMaj::Erreur
                                && etat.maj.nouvelle.is_none()
                            {
                                etat.maj.etat = EtatMaj::HorsLigne;
                            }
                            if verifier(&v, &etat, &mut bref) {
                                return Ok(());
                            }
                            break;
                        }
                    }
                }
            })();
            if connection.is_ok() {
                if etat.association.is_some() {
                    let _ = client.envoyer(&json!({"id":2,"demande":"association.annuler"}));
                }
                return;
            }
        }
        let premiere = rupture.is_none();
        let bascule = canal_interrompu(&mut etat, &mut rupture, Instant::now());
        if (premiere || !bascule) && sortie.send((Box::new(etat.clone()), None)).is_err() {
            return;
        }
        if bascule {
            // Même cadence que la lecture du canal actif. Ne jamais rejouer un clic de maintenance.
            if let Err(mpsc::RecvTimeoutError::Disconnected) =
                entree.recv_timeout(Duration::from_millis(100))
            {
                return;
            }
            continue;
        }
        match entree.recv_timeout(Duration::from_secs(3)) {
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
            Err(mpsc::RecvTimeoutError::Timeout) | Ok(Commande::PageOuverte(_)) => (),
            Ok(c) => {
                let message = if matches!(c, Commande::Reparer | Commande::Desinstaller)
                    && etat.autorise(&c)
                {
                    if preferences::maintenance(matches!(c, Commande::Desinstaller)).is_ok() {
                        continue;
                    }
                    Bref::MaintenanceIndisponible
                } else {
                    Bref::ServiceIndisponible
                };
                if sortie
                    .send((Box::new(etat.clone()), Some(message)))
                    .is_err()
                {
                    return;
                }
            }
        }
    }
}

struct Canal(SyncSender<Commande>, Rc<std::cell::Cell<bool>>);
impl Moteur for Canal {
    fn commande(&self, c: Commande) {
        if self.0.try_send(c).is_err() {
            self.1.set(true);
        }
    }
}

pub fn ouvrir(association: bool, arriere_plan: bool) -> Result<(), String> {
    ouvrir_bureau(association, arriere_plan, false)
}

pub fn ouvrir_apres_erreur() -> Result<(), String> {
    ouvrir_bureau(false, false, true)
}

fn ouvrir_bureau(association: bool, arriere_plan: bool, erreur_compte: bool) -> Result<(), String> {
    let Some(instance) = crate::instance::Instance::prendre(association, arriere_plan)? else {
        return Ok(());
    };
    let (tx, rx) = mpsc::sync_channel(8);
    let (etat, entre) = mpsc::sync_channel(8);
    let surcharge = Rc::new(std::cell::Cell::new(false));
    let canal = Rc::new(Canal(tx, surcharge.clone()));
    let ui = Rc::new(Interface::nouvelle(canal.clone()).map_err(|e| e.to_string())?);
    ui.fenetre
        .set_texte_licences(include_str!("../../LICENSE").into());
    let mut debut = initial();
    preferences::lire(&mut debut.reglages);
    ui.appliquer(&debut);
    let diagnostics = crate::rapports::Suivi::ouvrir(&ui.fenetre, |f| {
        f.get_confirmation() == crate::Confirmation::Aucune
            && !f.get_activation_requise()
            && f.get_page() != crate::Page::Association
    });
    crate::systeme::placer(ui.fenetre.window(), false);
    ui.fenetre.show().map_err(|e| e.to_string())?;
    if erreur_compte {
        ui.bref(&Bref::MajImpossible);
    }
    let masquee = Arc::new(AtomicBool::new(arriere_plan));
    let visibilite = masquee.clone();
    std::thread::spawn(move || suivre(rx, etat, visibilite, erreur_compte));
    let apparence = Rc::new(std::cell::Cell::new(debut.reglages.apparence));
    let _theme = crate::systeme::suivre_principale(&ui.fenetre, {
        let choix = apparence.clone();
        move || choix.get()
    });
    let suivi = slint::Timer::default();
    let mut associer = association;
    // Le premier show() ne crée pas encore le HWND sur tous les bureaux.
    // La fenêtre reste utilisable même si Explorer n’a pas encore sa zone de notification.
    let mut icone: Option<crate::notification::Icone> = None;
    let mut derniere_maj = Instant::now();
    let mut statut = crate::notification::Statut::lire(&debut);
    let mut erreur_icone = false;
    let mut masquer = arriere_plan;
    suivi.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(50),
        move || {
            if instance.fermeture_demandee() {
                let _ = slint::quit_event_loop();
                return;
            }
            if surcharge.replace(false) {
                ui.bref(&Bref::ServiceOccupe);
            }
            let mut modifier = false;
            while let Ok((etat, bref)) = entre.try_recv() {
                statut = crate::notification::Statut::lire(&etat);
                modifier = true;
                apparence.set(etat.reglages.apparence);
                if let Ok(d) = &diagnostics {
                    d.bureau(&etat);
                }
                ui.appliquer(&etat);
                if associer && etat.pc == EtatPc::Pret {
                    associer = false;
                    if etat.session.is_none()
                        && etat.appareils.is_empty()
                        && etat.autorise(&Commande::PageOuverte(Page::Association))
                    {
                        ui.ouvrir_page(Page::Association);
                    }
                }
                if let Some(b) = bref {
                    ui.bref(&b);
                }
            }
            if icone.is_none()
                && (!erreur_icone || derniere_maj.elapsed() >= Duration::from_secs(2))
            {
                match crate::notification::Icone::nouvelle(ui.fenetre.window()) {
                    Ok(nouvelle) => {
                        icone = Some(nouvelle);
                        modifier = true;
                    }
                    Err(_) => {
                        if !erreur_icone {
                            ui.bref(&Bref::IconeIndisponible);
                        }
                        erreur_icone = true;
                        derniere_maj = Instant::now();
                    }
                }
            }
            let Some(icone) = icone.as_mut() else {
                return;
            };
            // Windows peut perdre la surface de dessin après SW_HIDE. Slint doit
            // redessiner tout le contenu même si les données du service sont identiques.
            let reduite = icone.masquee();
            masquee.store(reduite, Ordering::Relaxed);
            if reduite != ui.fenetre.get_reduite() {
                ui.fenetre.set_reduite(reduite);
                if !reduite {
                    ui.fenetre.window().request_redraw();
                }
            }
            let (rappel, demande_association) = instance.demandes();
            if icone.demande_quitter() && !statut.installation && !ui.fenetre.get_sortie_en_cours()
            {
                masquer = false;
                ui.fenetre.set_sortie_impossible(false);
                ui.fenetre.set_confirmation(crate::Confirmation::Quitter);
            }
            let demande_association = icone.demande_association() || demande_association;
            if let Some(pause) = icone.demande_pause()
                && !statut.bloque()
            {
                canal.commande(if pause {
                    Commande::MettreEnPause
                } else {
                    Commande::Reprendre
                });
            }
            if rappel || demande_association {
                masquer = false;
                icone.ouvrir();
                if demande_association && !statut.bloque() {
                    if statut.pc == EtatPc::Pret {
                        ui.ouvrir_page(Page::Association);
                    } else if statut.pc == EtatPc::Demarrage {
                        associer = true;
                    } else {
                        ui.bref(&Bref::ServiceIndisponible);
                    }
                }
            }
            if icone.demande_reglages() && !statut.bloque() {
                ui.ouvrir_page(Page::Reglages);
            }
            if modifier || derniere_maj.elapsed() >= Duration::from_secs(2) {
                let echec = icone.afficher(statut).is_err();
                if masquer && modifier {
                    if !echec && statut.actif && !statut.obligatoire {
                        icone.masquer();
                    }
                    masquer = false;
                }
                if statut.obligatoire || echec {
                    icone.retablir_si_masquee();
                }
                if echec && !erreur_icone {
                    ui.bref(&Bref::IconeIndisponible);
                }
                erreur_icone = echec;
                derniere_maj = Instant::now();
            }
        },
    );
    slint::run_event_loop().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vue_session(appareil: Option<&str>) -> Value {
        json!({"session":{"active":appareil.is_some(),"appareil":appareil},
            "moteur":{"etat":if appareil.is_some() {"en_session"} else {"pret"}},
            "appareils":[],"mise_a_jour":{"obligatoire":false}})
    }

    #[test]
    fn quitter_verifie_la_session_avant_et_apres_la_commande() -> Result<(), String> {
        let mut e = initial();
        let mut appels = Vec::new();
        preparer_sortie(&mut e, true, "Téléphone", |_, nom| {
            appels.push(nom.to_owned());
            Ok(match appels.len() {
                1 => vue_session(Some("Téléphone")),
                2 => json!({}),
                _ => vue_session(None),
            })
        })?;
        assert_eq!(appels, ["etat", "session.terminer", "etat"]);
        assert_eq!(e.pc, EtatPc::Pret);
        for active in [false, true] {
            preparer_sortie(&mut e, active, "Téléphone", |_, nom| {
                assert_eq!(nom, "etat");
                Ok(vue_session(None))
            })?;
            assert!(
                preparer_sortie(&mut e, active, "Téléphone", |_, nom| {
                    assert_eq!(nom, "etat");
                    Ok(vue_session(Some("Tablette")))
                })
                .is_err()
            );
        }
        Ok(())
    }

    #[test]
    fn quitter_ne_prend_pas_un_accuse_pour_une_fin_de_session() {
        for panne in [Some(1), Some(2), Some(3), None] {
            let mut e = initial();
            let mut appel = 0;
            let resultat = preparer_sortie(&mut e, true, "Téléphone", |_, _| {
                appel += 1;
                if Some(appel) == panne {
                    return Err("Canal interrompu".into());
                }
                Ok(vue_session(Some("Téléphone")))
            });
            assert_eq!(resultat.is_err(), panne.is_some());
            if panne.is_none() {
                assert_eq!(e.pc, EtatPc::Session);
            }
        }
    }

    #[test]
    fn quitter_attend_un_etat_explicite_de_fin_sur_le_canal() -> Result<(), String> {
        let mut e = initial();
        actualiser(&mut e, &vue_session(Some("Téléphone")))?;
        assert!(attendre_fin(&mut e, "Téléphone", |_| Ok(None)).is_err());
        assert!(attendre_fin(&mut e, "Téléphone", |_| Err("Canal fermé".into())).is_err());
        assert!(attendre_fin(&mut e, "Tablette", |_| panic!("Aucune attente")).is_err());
        let mut messages = [Some("Téléphone"), None].into_iter();
        attendre_fin(&mut e, "Téléphone", |_| {
            let mut v = vue_session(messages.next().expect("Deux messages attendus"));
            v["evenement"] = json!("etat");
            Ok(Some(v))
        })?;
        assert_eq!(messages.len(), 0);
        assert_eq!(e.pc, EtatPc::Pret);
        Ok(())
    }

    #[test]
    fn coupure_attendue_puis_nouvelle_version_sans_fausse_panne() -> Result<(), String> {
        let depart = Instant::now();
        for obligatoire in [false, true] {
            let mut e = initial();
            let mut v = json!({"session":{"active":false},"moteur":{"etat":"pret"},"appareils":[],
                "mise_a_jour":{"version":"1.0.0","nouvelle":"1.1.0","installation":true,"obligatoire":obligatoire}});
            actualiser(&mut e, &v)?;
            let mut depuis = None;
            for temps in [
                Duration::ZERO,
                Duration::from_millis(457),
                Duration::from_secs(3),
            ] {
                assert!(canal_interrompu(&mut e, &mut depuis, depart + temps));
                assert_eq!(e.pc, EtatPc::Demarrage);
                assert_eq!(e.maj.etat, EtatMaj::Installation);
                assert_eq!(e.maj.obligatoire, obligatoire);
                assert!(!e.autorise(&Commande::Reparer));
            }
            v["mise_a_jour"] = json!({"version":"1.1.0","installation":false,"obligatoire":false});
            actualiser(&mut e, &v)?;
            assert_eq!(e.pc, EtatPc::Pret);
            assert_eq!(e.maj.version, "1.1.0");
            assert_eq!(e.maj.etat, EtatMaj::AJour);
            assert!(!canal_interrompu(
                &mut e,
                &mut depuis,
                depart + Duration::from_secs(4)
            ));
            assert_eq!(e.pc, EtatPc::Indisponible);
        }
        Ok(())
    }

    #[test]
    fn le_retour_du_canal_ne_montre_pas_un_accueil_local_provisoire() -> Result<(), String> {
        let rendu = crate::rendu::Rendu::installer()?;
        let (tx, _) = mpsc::sync_channel(1);
        let ui =
            Interface::nouvelle(Rc::new(Canal(tx, Rc::default()))).map_err(|e| e.to_string())?;
        let fenetre = ui.fenetre.window();
        fenetre.show().map_err(|e| e.to_string())?;
        fenetre.set_size(slint::PhysicalSize::new(430, 600));
        ui.fenetre.global::<crate::Mouvement>().set_vivant(false);
        let image = |e: &EtatApp, nom: &str| -> Result<_, String> {
            ui.appliquer(e);
            rendu.avancer(Duration::from_secs(1));
            if let Some(d) = std::env::var_os("ACCIO_APERCUS") {
                rendu.photographier(
                    430.,
                    600.,
                    1.,
                    &std::path::PathBuf::from(d).join(format!("{nom}.png")),
                )?;
            }
            fenetre.take_snapshot().map_err(|e| e.to_string())
        };
        let mut e = initial();
        let mut v = json!({"session":{"active":false},"pc":{"nom":"PC du salon"},
            "appareils":[{"nom":"Téléphone"}],"moteur":{"etat":"pret"},"acces":{"etat":"actif"},
            "mise_a_jour":{"version":"1.0.0","installation":true,"nouvelle":"1.1.0","obligatoire":false}});
        actualiser(&mut e, &v)?;
        let reference = image(&e, "installation")?;
        assert!(canal_interrompu(&mut e, &mut None, Instant::now()));
        v["mise_a_jour"] = json!({"version":"1.1.0","installation":true,"sequence_compte":null,
            "erreur":false,"obligatoire":false,"preparation":false});
        v["acces"]["etat"] = json!("demarrage");
        for moteur in ["demarrage", "pret"] {
            v["moteur"]["etat"] = json!(moteur);
            actualiser(&mut e, &v)?;
            assert_eq!(e.acces, Acces::Connexion);
            assert_eq!(e.maj.etat, EtatMaj::Installation);
            assert!(reference.as_bytes() == image(&e, moteur)?.as_bytes());
        }
        // Ordre inverse, le reçu est confirmé avant le moteur.
        v["mise_a_jour"]["installation"] = json!(false);
        v["mise_a_jour"]["sequence_compte"] = json!(2);
        v["moteur"]["etat"] = json!("demarrage");
        actualiser(&mut e, &v)?;
        assert_eq!(e.maj.etat, EtatMaj::Installation);
        assert!(reference.as_bytes() == image(&e, "recu")?.as_bytes());
        v["moteur"]["etat"] = json!("pret");
        actualiser(&mut e, &v)?;
        assert_eq!(e.maj.etat, EtatMaj::AJour);
        assert_eq!(e.acces, Acces::Connexion);
        assert!(reference.as_bytes() != image(&e, "connexion")?.as_bytes());
        v["acces"]["etat"] = json!("actif");
        actualiser(&mut e, &v)?;
        assert!(matches!(e.acces, Acces::Actif { .. }));
        image(&e, "actif")?;
        v["acces"]["etat"] = json!("connexion-requise");
        actualiser(&mut e, &v)?;
        assert_eq!(e.acces, Acces::Desactive);
        image(&e, "local")?;
        Ok(())
    }

    #[test]
    fn une_panne_reelle_n_est_pas_masquee() {
        let depart = Instant::now();
        let mut depuis = None;
        let mut e = initial();
        for phase in [
            EtatMaj::AJour,
            EtatMaj::Recherche,
            EtatMaj::Disponible,
            EtatMaj::Telechargement,
            EtatMaj::ApresSession,
            EtatMaj::Erreur,
            EtatMaj::HorsLigne,
        ] {
            e.maj.etat = phase;
            assert!(!canal_interrompu(&mut e, &mut depuis, depart));
            assert_eq!(e.pc, EtatPc::Indisponible);
        }
        e.maj.etat = EtatMaj::Installation;
        assert!(canal_interrompu(&mut e, &mut depuis, depart));
        assert!(canal_interrompu(
            &mut e,
            &mut depuis,
            depart + DELAI_BASCULE / 2
        ));
        assert!(!canal_interrompu(
            &mut e,
            &mut depuis,
            depart + DELAI_BASCULE
        ));
        assert_eq!(e.pc, EtatPc::Indisponible);
        assert_eq!(e.maj.etat, EtatMaj::Erreur);
        assert!(depuis.is_none());
    }

    #[test]
    fn reprise_uniquement_apres_retour_du_reseau_et_hors_session() {
        let mut e = initial();
        e.pc = EtatPc::Pret;
        e.maj.version = "1.0.0".into();
        e.maj.obligatoire = true;
        e.maj.etat = EtatMaj::Erreur;
        assert!(!reprendre_recherche(&mut e, Some(true)));
        assert!(!reprendre_recherche(&mut e, Some(false)));
        assert_eq!(e.maj.etat, EtatMaj::HorsLigne);
        assert!(!reprendre_recherche(&mut e, None));
        e.pc = EtatPc::Session;
        assert!(!reprendre_recherche(&mut e, Some(true)));
        e.pc = EtatPc::Pret;
        assert!(reprendre_recherche(&mut e, Some(true)));
        assert!(!reprendre_recherche(&mut e, Some(true)));
        assert!(e.maj.obligatoire);
        e.maj.etat = EtatMaj::Erreur;
        e.maj.nouvelle = Some("2.0.0".into());
        assert!(!reprendre_recherche(&mut e, Some(false)));
        assert_eq!(e.maj.etat, EtatMaj::Erreur);
    }

    #[test]
    fn association_incomplete_ou_refusee_ne_conserve_aucun_code() -> Result<(), String> {
        let bon = json!({"code":"ABCD-EFGH-JKLM", "qr_svg":"<svg/>", "expire_a":123});
        for cle in ["code", "qr_svg", "expire_a"] {
            let mut incomplet = bon.clone();
            incomplet[cle] = Value::Null;
            assert_eq!(code_association(Some(&incomplet)), code_association(None));
        }
        let mut e = initial();
        let mut v = vue_session(None);
        e.association = Some(code_association(None));
        v["association"] = json!({"etat":"aucune"});
        actualiser(&mut e, &v)?;
        assert_eq!(e.association, Some(code_association(None)));
        for (etat, attendu) in [
            ("appaire", EtapeAssociation::Reussie),
            ("bloquee", EtapeAssociation::Bloquee),
            ("expiree", EtapeAssociation::Expiree),
            ("refusee", EtapeAssociation::Impossible),
        ] {
            e.association = Some(code_association(Some(&bon)));
            v["association"] = json!({"etat":etat, "appareil":"Tablette"});
            actualiser(&mut e, &v)?;
            let a = e.association.as_ref().expect("état de la tentative");
            assert_eq!(a.etape, attendu);
            assert!(a.code.is_empty() && a.qr_svg.is_empty());
        }
        Ok(())
    }

    #[test]
    fn association_initiale_requiert_un_service_pret_et_une_liste_vide() {
        let mut v = json!({"ok":true,"id":1,"donnees":{"session":{"active":false},"moteur":{"etat":"pret"},"appareils":[],"mise_a_jour":{"obligatoire":false}}});
        assert!(proposer_association(&v));
        assert_eq!(suite_installation(&v, true), "premier-appareil");
        assert_eq!(suite_installation(&v, false), "termine");
        for champ in ["mise_a_jour", "licence", "session"] {
            let mut partiel = v.clone();
            partiel["donnees"][champ] = json!({});
            assert_eq!(suite_installation(&partiel, true), "termine");
        }
        let mut protege = v.clone();
        protege["donnees"]["licence"] = json!({"autorise":false,"etat":"initiale"});
        protege["donnees"]["moteur"]["etat"] = json!("demarrage");
        assert_eq!(suite_installation(&protege, true), "activation");
        protege["donnees"]["appareils"] = json!([{"id":"a"}]);
        assert_eq!(suite_installation(&protege, false), "activation");
        protege["donnees"]["mise_a_jour"]["obligatoire"] = json!(true);
        assert_eq!(suite_installation(&protege, false), "termine");
        for liste in [json!([{"id":"a"},{"id":"b"}]), Value::Null] {
            v["donnees"]["appareils"] = liste;
            assert!(!proposer_association(&v));
        }
        v["donnees"]["appareils"] = json!([]);
        v["donnees"]["moteur"]["etat"] = json!("demarrage");
        assert!(!proposer_association(&v));
        v["donnees"]["moteur"]["etat"] = json!("pret");
        v["donnees"]["mise_a_jour"]["obligatoire"] = json!(true);
        assert!(!proposer_association(&v));
    }
    #[test]
    fn activation_interrompue_reste_bloquante_et_reessayable() -> Result<(), String> {
        let mut e = initial();
        let mut v = json!({"session":{"active":false}, "appareils":[], "moteur":{"etat":"pret"},
            "mise_a_jour":{"obligatoire":true, "installation":true, "nouvelle":"2.0.0"}});
        actualiser(&mut e, &v)?;
        assert_eq!(e.maj.etat, EtatMaj::Installation);
        assert!(!e.autorise(&Commande::InstallerMaj));
        v["mise_a_jour"]["installation"] = json!(false);
        v["mise_a_jour"]["erreur"] = json!(true);
        actualiser(&mut e, &v)?;
        assert_eq!(e.maj.etat, EtatMaj::Erreur);
        assert!(e.autorise(&Commande::InstallerMaj));
        assert!(!e.autorise(&Commande::NouveauCode));
        Ok(())
    }

    #[test]
    fn reprise_du_telechargement_conserve_le_blocage() -> Result<(), String> {
        let mut e = initial();
        let mut v = json!({"session":{"active":false}, "appareils":[], "moteur":{"etat":"pret"},
            "mise_a_jour":{"obligatoire":true, "preparation":true}});
        actualiser(&mut e, &v)?;
        assert_eq!(e.maj.etat, EtatMaj::Recherche);
        v["mise_a_jour"]["pourcentage"] = json!(37);
        actualiser(&mut e, &v)?;
        assert_eq!(e.maj.etat, EtatMaj::Telechargement);
        assert_eq!(e.maj.progression, 0.37);
        assert!(e.maj.nouvelle.is_none());
        assert!(!e.autorise(&Commande::NouveauCode));
        v["mise_a_jour"]["preparation"] = json!(false);
        v["mise_a_jour"]["erreur"] = json!(true);
        actualiser(&mut e, &v)?;
        assert_eq!(e.maj.progression, 0.0);
        assert_eq!(e.maj.etat, EtatMaj::Erreur);
        assert!(e.autorise(&Commande::RechercherMaj));
        assert!(!e.autorise(&Commande::NouveauCode));
        Ok(())
    }

    #[test]
    fn un_evenement_du_service_ne_change_pas_le_demarrage_du_compte() -> Result<(), String> {
        for actif in [false, true] {
            let mut e = initial();
            e.reglages.demarrer_avec_windows = actif;
            let v = json!({"session":{"active":false},"appareils":[],"moteur":{"etat":"pret"},
                "reglages":{"demarrage_avec_windows":!actif,"mises_a_jour_auto":true}});
            actualiser(&mut e, &v)?;
            assert_eq!(e.reglages.demarrer_avec_windows, actif);
            assert!(e.reglages.maj_auto);
        }
        Ok(())
    }

    #[test]
    fn choix_image_selon_le_service_et_les_moniteurs() -> Result<(), String> {
        let mut e = initial();
        let mut v = json!({"session":{"active":false},"appareils":[],"moteur":{"etat":"pret"},
            "reglages":{"image":{"ecran_pc":false,"qualite":"1440p"}}});
        actualiser(&mut e, &v)?;
        assert_eq!(e.reglages.ecran.options.len(), 1);
        assert_eq!(e.reglages.qualite.index, 2);
        v["ecran"] = json!({"definition_pc":"1920 × 1080"});
        actualiser(&mut e, &v)?;
        assert_eq!(e.reglages.ecran.options.len(), 2);
        v["reglages"]["image"]["ecran_pc"] = json!(true);
        v["ecran"] = Value::Null;
        actualiser(&mut e, &v)?;
        assert_eq!(e.reglages.ecran.index, 1);
        assert_eq!(e.reglages.ecran.options.len(), 2);
        v["reglages"] = json!({});
        actualiser(&mut e, &v)?;
        assert!(e.reglages.ecran.options.is_empty() && e.reglages.qualite.options.is_empty());
        Ok(())
    }

    #[test]
    fn connexion_uniquement_chez_le_fournisseur() {
        assert!(lien_autorise("https://login.tailscale.com/a/test-abc_1"));
        for mauvais in [
            "http://login.tailscale.com/a/test",
            "https://login.tailscale.com.evil.example/a/test",
            "https://login.tailscale.com@evil.example/a/test",
            "https://login.tailscale.com/a/",
            "https://login.tailscale.com/a/../",
            "https://login.tailscale.com/a/test\0",
            "file:///C:/test",
        ] {
            assert!(!lien_autorise(mauvais));
        }
    }

    #[test]
    #[ignore = "lecture seule du service de la console"]
    fn etat_reel_sans_donnees_personnelles() -> Result<(), String> {
        let (client, _) = connecter()?;
        let mut etat = initial();
        let reponse = demander(&client, &mut etat, "etat", json!({}))?;
        actualiser(&mut etat, &reponse)?;
        assert!(!etat.nom_pc.is_empty());
        assert_eq!(
            etat.appareils.len(),
            reponse["appareils"].as_array().expect("liste").len()
        );
        Ok(())
    }
}
