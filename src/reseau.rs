//! Pont réseau (accès partout) : le processus `accio-pc-reseau.exe` (Go, `reseau/pont`).
//!
//! Le compagnon le lance et le suit : une commande par ligne sur son entrée, son état en JSON sur
//! sa sortie à chaque changement, son journal sur sa sortie d'erreur. La fin de son entrée
//! l'arrête : si le compagnon disparaît, le pont s'arrête aussi.
//!
//! Le lien de connexion ([`EtatReseau::lien`]) contient une clé temporaire : il va à l'interface,
//! jamais dans un journal. `EtatReseau` n'implémente donc pas `Debug`, et une ligne d'état
//! illisible n'est jamais recopiée.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Nom de l'exécutable du pont, à côté de celui du compagnon
pub const EXECUTABLE: &str = "accio-pc-reseau.exe";

/// État publié par le pont (voir `reseau/pont/pont.go`, type `Etat`)
#[derive(serde::Deserialize, Clone, Default, PartialEq, Eq)]
#[serde(default)]
pub struct EtatReseau {
    /// demarrage, connexion-requise, approbation-requise, actif, pause
    pub etat: String,
    /// Lien de connexion ou de prolongation : pour l'interface seulement
    pub lien: String,
    pub compte: String,
    /// Nom complet du PC dans le réseau
    pub nom: String,
    /// Adresse IPv4 du PC dans le réseau
    pub adresse: String,
    /// Fin de la connexion au compte (secondes Unix), 0 : aucune
    pub expiration: i64,
    /// Tous les ports relayés sont ouverts
    pub relais: bool,
    pub erreur: String,
}

impl EtatReseau {
    /// Résumé pour un journal : ni lien, ni adresse, ni compte
    pub fn resume(&self) -> String {
        let mut r = if self.etat.is_empty() {
            "inconnu".to_owned()
        } else {
            self.etat.clone()
        };
        if self.relais {
            r.push_str(", relais actif");
        }
        if !self.lien.is_empty() {
            r.push_str(", lien de connexion prêt");
        }
        if !self.erreur.is_empty() {
            r.push_str(", erreur : ");
            r.push_str(&self.erreur);
        }
        r
    }
}

/// Commandes comprises par le pont
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Commande {
    /// Nouveau lien de connexion au compte
    Connexion,
    /// Lien de prolongation de la connexion
    Prolonger,
    /// Accès partout suspendu, compte gardé
    Pause,
    Reprise,
    Deconnexion,
}

impl Commande {
    fn texte(self) -> &'static str {
        match self {
            Commande::Connexion => "connexion",
            Commande::Prolonger => "prolonger",
            Commande::Pause => "pause",
            Commande::Reprise => "reprise",
            Commande::Deconnexion => "deconnexion",
        }
    }

    pub fn depuis(texte: &str) -> Option<Commande> {
        [
            Commande::Connexion,
            Commande::Prolonger,
            Commande::Pause,
            Commande::Reprise,
            Commande::Deconnexion,
        ]
        .into_iter()
        .find(|c| c.texte() == texte)
    }
}

/// Réglages du lancement
pub struct Reglages<'a> {
    pub exe: &'a Path,
    /// État du nœud (sa clé) : dossier réservé au système en production
    pub dossier: &'a Path,
    /// Nom du PC dans le réseau
    pub nom: &'a str,
    /// Port de base du moteur
    pub base: u16,
    /// UDP base + 9 et canal Accio seulement ; aucun port historique relayé.
    pub natif: bool,
}

/// Exécutable du pont à côté de celui du compagnon
pub fn chemin_exe() -> Result<PathBuf, String> {
    let moi = std::env::current_exe().map_err(|e| format!("chemin du compagnon : {e}"))?;
    Ok(moi.with_file_name(EXECUTABLE))
}

type Journal = Arc<dyn Fn(&str) + Send + Sync>;

/// Lignes d'un flux jusqu'à sa fin. Une ligne qui n'est pas en UTF-8 est gardée (caractères
/// remplacés) : elle n'arrête pas la lecture.
fn lignes(flux: impl std::io::Read) -> impl Iterator<Item = String> {
    let mut lecteur = BufReader::new(flux);
    std::iter::from_fn(move || {
        let mut octets = Vec::new();
        match lecteur.read_until(b'\n', &mut octets) {
            Ok(0) | Err(_) => None,
            Ok(_) => Some(
                String::from_utf8_lossy(&octets)
                    .trim_end_matches(['\r', '\n'])
                    .to_owned(),
            ),
        }
    })
}

/// Le processus du pont en marche
pub struct Pont {
    enfant: Child,
    entree: Option<ChildStdin>,
    etat: Arc<Mutex<EtatReseau>>,
    lecteurs: Vec<JoinHandle<()>>,
    arrete: bool,
}

impl Pont {
    /// Lance le pont. `quand_etat` reçoit chaque nouvel état, `journal` chaque ligne de son
    /// journal (sans lien ni adresse, garanti par le pont).
    pub fn lancer(
        r: &Reglages,
        quand_etat: impl Fn(&EtatReseau) + Send + 'static,
        journal: impl Fn(&str) + Send + Sync + 'static,
    ) -> Result<Pont, String> {
        if !r.exe.is_file() {
            return Err(format!("pont réseau absent : {}", r.exe.display()));
        }
        let mut cmd = Command::new(r.exe);
        cmd.arg("-dossier")
            .arg(r.dossier)
            .arg("-nom")
            .arg(r.nom)
            .arg("-base")
            .arg(r.base.to_string());
        if r.natif {
            cmd.arg("-natif");
        }
        Pont::lancer_commande(cmd, quand_etat, journal)
    }

    fn lancer_commande(
        mut cmd: Command,
        quand_etat: impl Fn(&EtatReseau) + Send + 'static,
        journal: impl Fn(&str) + Send + Sync + 'static,
    ) -> Result<Pont, String> {
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut enfant = cmd
            .spawn()
            .map_err(|e| format!("lancement du pont réseau : {e}"))?;
        let journal: Journal = Arc::new(journal);
        let etat = Arc::new(Mutex::new(EtatReseau::default()));
        let mut lecteurs = Vec::new();

        if let Some(sortie) = enfant.stdout.take() {
            let etat = Arc::clone(&etat);
            let journal = Arc::clone(&journal);
            lecteurs.push(std::thread::spawn(move || {
                for ligne in lignes(sortie) {
                    match serde_json::from_str::<EtatReseau>(&ligne) {
                        Ok(nouveau) => {
                            if let Ok(mut e) = etat.lock() {
                                *e = nouveau.clone();
                            }
                            quand_etat(&nouveau);
                        }
                        // La ligne peut contenir le lien : jamais recopiée
                        Err(_) => journal("pont réseau : état illisible"),
                    }
                }
            }));
        }
        if let Some(erreurs) = enfant.stderr.take() {
            let journal = Arc::clone(&journal);
            lecteurs.push(std::thread::spawn(move || {
                for ligne in lignes(erreurs) {
                    journal(&format!("pont réseau : {ligne}"));
                }
            }));
        }
        let entree = enfant.stdin.take();
        Ok(Pont {
            enfant,
            entree,
            etat,
            lecteurs,
            arrete: false,
        })
    }

    /// Dernier état publié
    pub fn etat(&self) -> EtatReseau {
        self.etat.lock().map(|e| e.clone()).unwrap_or_default()
    }

    /// Faux si le processus s'est arrêté (le service le relance)
    pub fn en_marche(&mut self) -> bool {
        matches!(self.enfant.try_wait(), Ok(None))
    }

    /// Handle du processus, valide tant que `self` vit : le service attend sa fin dessus
    #[cfg(windows)]
    pub fn processus(&self) -> std::os::windows::io::RawHandle {
        use std::os::windows::io::AsRawHandle as _;
        self.enfant.as_raw_handle()
    }

    pub fn commande(&mut self, c: Commande) -> Result<(), String> {
        let entree = self.entree.as_mut().ok_or("pont réseau arrêté")?;
        entree
            .write_all(format!("{}\n", c.texte()).as_bytes())
            .and_then(|()| entree.flush())
            .map_err(|e| format!("commande au pont réseau : {e}"))
    }

    /// Arrêt propre (fin de son entrée), de force après `delai`
    pub fn arreter(&mut self, delai: Duration) -> Result<(), String> {
        if self.arrete {
            return Ok(());
        }
        self.arrete = true;
        drop(self.entree.take());
        let fin = Instant::now() + delai;
        let mut force = false;
        loop {
            match self.enfant.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if Instant::now() < fin => std::thread::sleep(Duration::from_millis(50)),
                Ok(None) => {
                    force = true;
                    let _ = self.enfant.kill();
                    let _ = self.enfant.wait();
                    break;
                }
                Err(e) => return Err(format!("arrêt du pont réseau : {e}")),
            }
        }
        for l in self.lecteurs.drain(..) {
            let _ = l.join();
        }
        if force {
            Err("pont réseau arrêté de force".into())
        } else {
            Ok(())
        }
    }
}

impl Drop for Pont {
    fn drop(&mut self) {
        let _ = self.arreter(Duration::from_secs(5));
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::sync::mpsc;

    /// Faux pont en PowerShell 7 : même protocole que le vrai
    fn faux_pont(script: &str) -> Command {
        let mut cmd = Command::new("pwsh");
        cmd.args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            script,
        ]);
        cmd
    }

    const ECHO: &str = r#"
        [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
        [Console]::Out.WriteLine('{"etat":"connexion-requise","lien":"https://exemple.invalid/a/cle-temporaire","relais":false}')
        [Console]::Error.WriteLine('2026-12-02 10:00:00 réseau démarré')
        while ($null -ne ($l = [Console]::In.ReadLine())) {
            if ($l -eq 'pause') { [Console]::Out.WriteLine('{"etat":"pause","relais":false}') }
            if ($l -eq 'reprise') { [Console]::Out.WriteLine('{"etat":"actif","relais":true,"compte":"essai@exemple.invalid"}') }
            if ($l -eq 'connexion') { [Console]::Out.WriteLine('pas du JSON https://exemple.invalid/a/autre-cle') }
        }
        [Console]::Error.WriteLine('2026-12-02 10:00:01 arrêté (entrée fermée)')
    "#;

    fn lancer(script: &str) -> (Pont, mpsc::Receiver<EtatReseau>, Arc<Mutex<Vec<String>>>) {
        let (tx, rx) = mpsc::channel();
        let lignes = Arc::new(Mutex::new(Vec::new()));
        let l2 = Arc::clone(&lignes);
        let pont = Pont::lancer_commande(
            faux_pont(script),
            move |e| {
                let _ = tx.send(e.clone());
            },
            move |m| l2.lock().expect("journal").push(m.to_owned()),
        )
        .expect("lancement du faux pont");
        (pont, rx, lignes)
    }

    fn attendre(rx: &mpsc::Receiver<EtatReseau>, etat: &str) -> EtatReseau {
        loop {
            let e = rx
                .recv_timeout(Duration::from_secs(20))
                .unwrap_or_else(|_| panic!("état {etat} non reçu"));
            if e.etat == etat {
                return e;
            }
        }
    }

    #[test]
    fn etats_commandes_et_arret() {
        let (mut pont, rx, journal) = lancer(ECHO);
        let e = attendre(&rx, "connexion-requise");
        assert!(e.lien.starts_with("https://"));
        assert!(pont.en_marche());

        pont.commande(Commande::Pause).expect("pause");
        attendre(&rx, "pause");
        pont.commande(Commande::Reprise).expect("reprise");
        let e = attendre(&rx, "actif");
        assert!(e.relais);
        assert_eq!(pont.etat().etat, "actif");

        // Une ligne illisible (avec un lien) n'est pas recopiée
        pont.commande(Commande::Connexion).expect("connexion");
        std::thread::sleep(Duration::from_millis(500));

        pont.arreter(Duration::from_secs(10))
            .expect("arrêt propre par la fin de l'entrée");
        assert!(!pont.en_marche());
        assert!(pont.commande(Commande::Pause).is_err());

        let lignes = journal.lock().expect("journal").clone();
        assert!(lignes.iter().any(|l| l.contains("réseau démarré")));
        assert!(lignes.iter().any(|l| l.contains("état illisible")));
        assert!(lignes.iter().any(|l| l.contains("arrêté (entrée fermée)")));
        assert!(
            lignes.iter().all(|l| !l.contains("https://")),
            "lien dans le journal : {lignes:?}"
        );
    }

    #[test]
    fn arret_force_si_le_pont_ne_repond_pas() {
        let (mut pont, _rx, _journal) = lancer("Start-Sleep -Seconds 60");
        let debut = Instant::now();
        assert!(pont.arreter(Duration::from_millis(300)).is_err());
        assert!(debut.elapsed() < Duration::from_secs(10));
        assert!(!pont.en_marche());
    }

    #[test]
    fn ligne_non_utf8_gardee() {
        let flux: &[u8] = b"r\xe9seau d\xe9marr\xe9\r\nsuite\n";
        let l: Vec<String> = lignes(flux).collect();
        assert_eq!(l, vec!["r\u{fffd}seau d\u{fffd}marr\u{fffd}", "suite"]);
    }

    #[test]
    fn resume_sans_lien_ni_adresse() {
        let e = EtatReseau {
            etat: "actif".into(),
            lien: "https://exemple.invalid/a/cle".into(),
            compte: "essai@exemple.invalid".into(),
            adresse: "100.64.0.1".into(),
            relais: true,
            ..Default::default()
        };
        let r = e.resume();
        assert_eq!(r, "actif, relais actif, lien de connexion prêt");
    }

    #[test]
    fn commandes_reconnues() {
        assert!(Commande::depuis("pause") == Some(Commande::Pause));
        assert!(Commande::depuis("arret").is_none());
    }

    #[test]
    fn executable_absent() {
        let r = Reglages {
            exe: Path::new("introuvable-accio-pc-reseau.exe"),
            dossier: Path::new("."),
            nom: "pc",
            base: 48989,
            natif: false,
        };
        assert!(Pont::lancer(&r, |_| {}, |_| {}).is_err());
    }
}
