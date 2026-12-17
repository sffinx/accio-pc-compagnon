use accio_pc::installation_windows::appli;
use serde_json::Value;
use std::path::Path;
use std::process::Command;

fn sequence(v: &Value) -> Option<u64> {
    let m = &v["mise_a_jour"];
    // Sans licence, le service est disponible mais il ne doit pas démarrer
    // le moteur. Le compte doit quand même recevoir le correctif signé.
    let moteur = v["moteur"]["etat"].as_str();
    let activation_requise = moteur == Some("demarrage")
        && v["licence"]["autorise"] == false
        && matches!(v["licence"]["etat"].as_str(), Some(etat) if etat != "verification");
    if v["session"]["active"] != false
        || !(matches!(moteur, Some("pret" | "pause")) || activation_requise)
        || m["installation"] != false
        || m["obligatoire"] != false
        || m["erreur"] != false
        || m["preparation"] != false
    {
        return None;
    }
    m["sequence_compte"].as_u64().filter(|n| *n != 0)
}

/// Le service vient de confirmer la fin de sa transaction. On reste sous le jeton du compte.
pub(super) fn proposer(
    v: &Value,
    examinee: &mut Option<u64>,
    masquee: bool,
) -> Result<bool, String> {
    let Some(n) = sequence(v) else {
        return Ok(false);
    };
    if *examinee == Some(n) || !crate::preferences::maintenance_disponible() {
        return Ok(false);
    }
    if crate::preferences::assistant_en_cours()? {
        return Ok(false);
    }
    *examinee = Some(n);
    let source = match appli::preparer_bureau(n)? {
        appli::EtatBureau::SansAction => return Ok(false),
        appli::EtatBureau::Ajour(version) => {
            crate::preferences::actualiser_version(version)?;
            return Ok(false);
        }
        appli::EtatBureau::Synchroniser(source) => source,
    };
    let mut enfant = commande(&source)?;
    enfant
        .arg("--synchroniser")
        .arg(n.to_string())
        .arg(std::process::id().to_string())
        .arg(if masquee { "icone" } else { "fenetre" })
        .spawn()
        .map_err(|e| format!("Démarrage du nouveau bureau : {e}"))?;
    Ok(true)
}

fn commande(chemin: &Path) -> Result<Command, String> {
    use std::os::windows::process::CommandExt;
    let mut c = Command::new(chemin);
    c.current_dir(chemin.parent().ok_or("Emplacement du bureau absent.")?)
        .creation_flags(0x0800_0000);
    Ok(c)
}

fn attendre_sortie(pid: u32) -> Result<(), String> {
    use windows::Win32::Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };
    if pid == 0 || pid == std::process::id() {
        return Err("Processus de reprise invalide.".into());
    }
    // SÛRETÉ : attente seule, sans droit de terminer ni de modifier le processus.
    let p = match unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) } {
        Ok(h) => h,
        Err(e) if e.code() == ERROR_INVALID_PARAMETER.to_hresult() => {
            return Ok(());
        }
        Err(e) => return Err(format!("Attente du bureau : {e}")),
    };
    // SÛRETÉ : le handle appartient à cet appel. Même délai que l’assistant de maintenance.
    let r = unsafe { WaitForSingleObject(p, 5000) };
    unsafe {
        let _ = CloseHandle(p);
    }
    if r != WAIT_OBJECT_0 {
        return Err("L’ancien bureau est encore ouvert.".into());
    }
    Ok(())
}

pub fn terminer(n: u64, pid: u32, masquee: bool) -> Result<(), String> {
    attendre_sortie(pid)?;
    let (client, _) = crate::bureau::connecter()?;
    client.envoyer(&serde_json::json!({"id":1,"demande":"etat","parametres":{}}))?;
    let reponse = client
        .recevoir(std::time::Duration::from_secs(5))?
        .ok_or("État absent.")?;
    if reponse["ok"] != true || reponse["id"] != 1 || sequence(&reponse["donnees"]) != Some(n) {
        return Err("La version ou la session a changé.".into());
    }
    if crate::preferences::assistant_en_cours()? {
        return Err("La maintenance du compte est en cours.".into());
    }
    let bureau = appli::synchroniser_bureau(n)?;
    let mut c = commande(&bureau)?;
    if masquee {
        c.arg("--notification");
    }
    c.spawn()
        .map_err(|e| format!("Ouverture du bureau mis à jour : {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn synchroniser_un_bureau_non_active_apres_la_transaction_uniquement() {
        let mut v = json!({
            "session":{"active":false}, "moteur":{"etat":"demarrage"},
            "mise_a_jour":{"sequence_compte":36,"obligatoire":false,
                           "installation":false,"erreur":false,"preparation":false}
        });
        assert_eq!(sequence(&v), None);
        v["licence"] = json!({"autorise":false, "etat":"verification"});
        assert_eq!(sequence(&v), None);
        v["licence"]["etat"] = json!("initiale");
        assert_eq!(sequence(&v), Some(36));
        v["session"]["active"] = json!(true);
        assert_eq!(sequence(&v), None);
        v["session"]["active"] = json!(false);
        v["mise_a_jour"]["installation"] = json!(true);
        assert_eq!(sequence(&v), None);
        v["mise_a_jour"]["installation"] = json!(false);
        v["licence"]["autorise"] = json!(true);
        assert_eq!(sequence(&v), None);
    }

    #[test]
    fn attendre_la_fermeture_sans_terminer_le_processus() -> Result<(), String> {
        assert!(attendre_sortie(0).is_err());
        assert!(attendre_sortie(std::process::id()).is_err());
        let mut enfant = commande(&std::env::current_exe().map_err(|e| e.to_string())?)?
            .args(["--list", "--ignored"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
        attendre_sortie(enfant.id())?;
        assert!(enfant.wait().map_err(|e| e.to_string())?.success());
        Ok(())
    }

    #[test]
    fn attendre_le_service_valide_et_la_fin_de_session() {
        let mut v = json!({"session":{"active":false},"moteur":{"etat":"pret"},"mise_a_jour":{"sequence_compte":42,"obligatoire":false,"installation":false,"erreur":false,"preparation":false}});
        assert_eq!(sequence(&v), Some(42));
        for cle in ["installation", "obligatoire", "erreur", "preparation"] {
            v["mise_a_jour"][cle] = json!(true);
            assert_eq!(sequence(&v), None);
            v["mise_a_jour"][cle] = json!(false);
        }
        v["session"]["active"] = json!(true);
        assert_eq!(sequence(&v), None);
        v["session"]["active"] = json!(false);
        v["mise_a_jour"]["sequence_compte"] = Value::Null;
        assert_eq!(sequence(&v), None);
    }
}
