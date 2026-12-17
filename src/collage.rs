//! Canal à double certificat entre le PC et l'appli Accio PC (port de base − 3).
//!
//! - **TLS mutuel** : le PC présente le certificat du moteur (celui que l'appli a épinglé à
//!   l'appairage, `identite`) ; il n'accepte que le certificat d'un appareil appairé au moteur et
//!   activé, relu à chaque connexion (un appareil retiré est refusé aussitôt, et une connexion
//!   ouverte se ferme dans les 5 s). Pas de reprise de session TLS.
//! - **Anciens messages** (une demande par connexion, comme le script PowerShell qu'il remplace) :
//!   `MBCLIP1` (coller sur le PC), `MBCOPY1` (copier depuis le PC), `MBSEQ1` (compteur du
//!   presse-papiers), `MBDIAG1` (rapport de l'appli).
//! - **Messages versionnés** (`ACCIO1`) : une connexion qui reste ouverte, un objet JSON par ligne.
//!   État du PC (`pc.etat`), modes de l'écran (`ecran.modes`), choix du mode (`ecran.choix`),
//!   veille, verrouillage et arrêt du PC (`pc.evenement`).
//! - **Association v3** (`ACCIOASSOC3`) et **code manuel** (`ACCIOCODE2`) : pendant une
//!   association seulement, un appareil encore inconnu du moteur entre, préambule hybride exigé,
//!   pour prouver le code manuel ou qu'il a vu le QR code ; le PC approuve alors sa demande
//!   d'appairage et prouve à son tour ([`crate::association`], [`crate::code_manuel`]). Plus
//!   aucun échange en clair.
//!
//! Le journal ne reçoit jamais de texte collé ni d'adresse : seulement le nom de l'appareil
//! dans le moteur et des tailles. Format exact : `docs/collage.md`.

use std::collections::{HashMap, VecDeque};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use accio_pc_protocole::accio::avec_version;
use accio_pc_protocole::ecran::Image;
use accio_pc_protocole::{Accord, Offre, accio as messages};
use rustls::client::danger::HandshakeSignatureValid;
use rustls::crypto::{WebPkiSupportedAlgorithms, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{
    DigitallySignedStruct, DistinguishedName, ServerConfig, ServerConnection, SignatureScheme,
};
use serde_json::{Map, Value, json};

use crate::association::EnCours;
use crate::code_manuel::{self, CodeManuel, Issue};
use crate::ecran_session::{EtatEcran, Mode, Possibilite};
use crate::identite::Identite;
use crate::proprietaires::Registre;
use accio_pc_securite::association;
use accio_pc_securite::preuve::{self, IdentitePq, Preuve, Retenue, Role};
use accio_pc_securite::proprietaire::{self, Acte};

/// Écart du port du canal depuis la base (`ports`)
pub const ECART: i32 = -3;
/// Version des messages `ACCIO1`
pub const PROTOCOLE: u64 = accio_pc_protocole::PROTOCOLE;
/// Entête d'une demande (ligne), preuve d'association comprise (`ACCIOASSOC3` et 64 chiffres)
const ENTETE_MAX: usize = 192;
/// Texte collé ou copié, rapport de l'appli
const TEXTE_MAX: usize = 4 * 1024 * 1024;
/// Un message `ACCIO1`
const MESSAGE_MAX: usize = accio_pc_protocole::MESSAGE_MAX;
/// Une demande entière (anciens messages), ou chaque message
const DELAI_DEMANDE: Duration = Duration::from_secs(10);
/// Chaque étape du code manuel (le temps de taper n'en fait pas partie)
const DELAI_CODE: Duration = Duration::from_secs(30);
const DELAI_ECRITURE: Duration = Duration::from_secs(5);
/// `ACCIO1` : connexion fermée après ce silence (l'appli envoie `ping` toutes les 5 s)
const SILENCE_MAX: Duration = Duration::from_secs(30);
/// `ACCIO1` : l'état est comparé à ce qui a été envoyé à ce rythme
const SONDAGE: Duration = Duration::from_millis(250);
/// `ACCIO1` : l'appareil est revérifié à ce rythme (retiré entre-temps : connexion fermée)
const REVERIFICATION: Duration = Duration::from_secs(5);
const CONNEXIONS_MAX: usize = 16;
/// Une connexion refusée au plus par minute dans le journal
const REFUS_JOURNAL: Duration = Duration::from_secs(60);
/// Association v3 : la demande d'appairage au moteur peut arriver un peu après la preuve
const ATTENTE_DEMANDE: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 8 });

/// Presse-papiers de la session ouverte (`presse_papiers::Agent` dans le service)
pub trait PressePapiers: Send + Sync {
    fn sequence(&self) -> Result<u32, String>;
    fn lire(&self) -> Result<String, String>;
    fn ecrire(&self, texte: &str) -> Result<(), String>;
}

/// Ce que le canal demande au service
pub trait Hote: Send + Sync + 'static {
    fn offre(&self) -> Offre {
        Offre::socle()
    }
    /// Certificat et clé du moteur
    fn identite(&self) -> Result<Arc<Identite>, String>;
    /// Identité native additionnelle d'un PC migré, sélectionnée par son empreinte en SNI.
    fn identite_native(&self) -> Option<Arc<Identite>> {
        None
    }
    /// Nom dans le moteur de l'appareil appairé et activé qui présente ce certificat
    fn appareil(&self, certificat: &[u8]) -> Result<Option<String>, String>;
    /// [`Hote::appareil`], avec ce que le moteur retient de l'identité ML-DSA-87 de l'appareil
    fn appareil_pq(&self, certificat: &[u8]) -> Result<Option<(String, IdentitePq)>, String> {
        Ok(self.appareil(certificat)?.map(|n| (n, IdentitePq::Aucune)))
    }
    fn presse_papiers(&self) -> &dyn PressePapiers;
    /// Vrai après fermeture native ; faux lorsque cet hôte utilise le protocole historique.
    fn fermer_bureau(&self) -> Result<bool, String> {
        Ok(false)
    }
    fn session_presse_papiers(&self) -> Result<u32, String> {
        Ok(0)
    }
    /// État du PC envoyé à l'appli (`pc.etat`, sans `type` ni `version`)
    fn pc(&self) -> Value;
    /// Ce que l'écran sait faire, s'il a été relevé
    fn ecran(&self) -> Option<EtatEcran>;
    fn image(&self) -> Result<Image, &'static str> {
        Ok(Image::default())
    }
    /// Mode gardé pour l'appareil, s'il en a choisi un
    fn choix(&self, appareil: &str) -> Option<Mode>;
    fn garder_choix(&self, appareil: &str, mode: Mode) -> Result<(), String>;
    /// Relève l'écran (à la connexion de l'appli)
    fn actualiser_ecran(&self);
    /// Association v3 qu'attend l'interface (QR code ou code manuel)
    fn association(&self) -> Option<Arc<EnCours>> {
        None
    }
    /// L'appareil de ce certificat a prouvé l'association sur le canal : sa demande
    /// d'appairage est approuvée, sous ce nom. `Ok(None)` : demande pas encore arrivée au moteur.
    fn approuver_association(
        &self,
        _en_cours: &Arc<EnCours>,
        _certificat: &[u8],
    ) -> Result<Option<String>, String> {
        Err("association indisponible".into())
    }
    /// Un appareil déjà pleinement autorisé a prouvé l'association (l'appli avait oublié ce PC) :
    /// rien à approuver au moteur, l'association se termine sous son nom.
    fn reprendre_association(
        &self,
        _en_cours: &Arc<EnCours>,
        _appareil: &str,
    ) -> Result<(), String> {
        Err("association indisponible".into())
    }
    /// Preuve d'association fausse
    fn preuve_association_fausse(&self, _en_cours: &Arc<EnCours>) {}
    /// Clés de propriétaire connues de ce PC
    fn proprietaires(&self) -> Option<&Registre> {
        None
    }
    /// Un téléphone admis par une clé de propriétaire : sa demande d'accès au moteur, à ce nom
    /// et pour ce certificat, est approuvée. `Ok(None)` : demande pas encore arrivée.
    fn admettre(&self, _nom_demande: &str, _certificat: &[u8]) -> Result<Option<String>, String> {
        Err("admission indisponible".into())
    }
    /// Retire du moteur l'appareil de cette empreinte (hexadécimal)
    fn retirer(&self, _empreinte: &str) -> Result<(), String> {
        Err("retrait indisponible".into())
    }
    /// Appareils du moteur : empreinte, nom, début de la dernière session
    fn appareils(&self) -> Vec<(String, String, i64)> {
        Vec::new()
    }
    /// Code manuel de l'association en cours
    fn code_manuel(&self) -> Option<Arc<CodeManuel>>;
    /// Code annulé après trop d'échanges sans succès
    fn code_annule(&self, code: &Arc<CodeManuel>);
    /// Rapport de diagnostic de l'appli
    fn rapport(&self, appareil: &str, rapport: &[u8]) -> Result<(), String>;
    fn journal(&self, ligne: &str);
}

/// Événements du PC (veille, verrouillage, arrêt) : envoyés aux appareils connectés en
/// `ACCIO1`. Créés avant le serveur : le gestionnaire du service les signale.
#[derive(Default)]
pub struct Evenements {
    historique: Mutex<(u64, VecDeque<(u64, &'static str)>)>,
    // Pair : presse-papiers accessible. Chaque verrouillage invalide les demandes en cours.
    session: std::sync::atomic::AtomicU64,
}

impl Evenements {
    pub fn signaler(&self, evenement: &'static str) {
        let verrou = match evenement {
            "verrouillage" => Some(true),
            "deverrouillage" => Some(false),
            _ => None,
        };
        if let Some(verrou) = verrou {
            let _ = self
                .session
                .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                    ((n % 2 == 1) != verrou).then(|| n.wrapping_add(1))
                });
        }
        if let Ok(mut e) = self.historique.lock() {
            e.0 += 1;
            let n = e.0;
            e.1.push_back((n, evenement));
            while e.1.len() > 16 {
                e.1.pop_front();
            }
        }
    }

    fn verifier_presse_papiers(&self, debut: u64) -> Result<(), String> {
        if debut % 2 == 1 || self.session.load(Ordering::Acquire) != debut {
            return Err("Session verrouillée ou modifiée pendant le collage.".into());
        }
        Ok(())
    }

    fn dernier(&self) -> u64 {
        self.historique.lock().map(|e| e.0).unwrap_or(0)
    }

    /// Événements signalés après `vu`, qui avance
    fn depuis(&self, vu: &mut u64) -> Vec<&'static str> {
        let Ok(e) = self.historique.lock() else {
            return Vec::new();
        };
        let nouveaux =
            e.1.iter()
                .filter(|(n, _)| *n > *vu)
                .map(|(_, x)| *x)
                .collect();
        *vu = e.0;
        nouveaux
    }
}

struct Partage {
    hote: Arc<dyn Hote>,
    evenements: Arc<Evenements>,
    arret: AtomicBool,
    connexions: AtomicUsize,
    /// Dernier numéro de version donné (`pc.etat`, `ecran.modes`)
    version: Mutex<u64>,
    /// Version du dernier choix accepté, par appareil
    versions_choix: Mutex<HashMap<String, u64>>,
    /// Dernier refus écrit au journal, refus tus depuis
    refus: Mutex<(Option<Instant>, u32)>,
}

impl Partage {
    /// Numéro croissant, au moins l'heure en millisecondes : il croît aussi d'un démarrage du
    /// service à l'autre
    fn version(&self) -> u64 {
        let maintenant = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
        let Ok(mut v) = self.version.lock() else {
            return maintenant;
        };
        *v = (*v + 1).max(maintenant);
        *v
    }

    fn refuser(&self, raison: &str) {
        let Ok(mut r) = self.refus.lock() else {
            return;
        };
        if r.0.is_some_and(|t| t.elapsed() < REFUS_JOURNAL) {
            r.1 += 1;
            return;
        }
        let tus = std::mem::take(&mut r.1);
        r.0 = Some(Instant::now());
        drop(r);
        let suite = if tus > 0 {
            format!(" ; {tus} autres refus depuis le précédent")
        } else {
            String::new()
        };
        self.hote
            .journal(&format!("Collage : connexion refusée ({raison}){suite}"));
    }

    fn config_tls(self: &Arc<Self>) -> Result<Arc<ServerConfig>, String> {
        let identite = self.hote.identite()?;
        // TLS 1.3 et échange hybride seulement (`accio_pc_securite::tls`) : aucun repli classique.
        let fournisseur = accio_pc_securite::tls::fournisseur_partage();
        let verificateur = Arc::new(AppareilAppaire {
            hote: Arc::clone(&self.hote),
            algorithmes: fournisseur.signature_verification_algorithms,
        });
        let resolver = IdentitesTls::nouveau(&identite, self.hote.identite_native().as_deref())?;
        let mut config = ServerConfig::builder_with_provider(fournisseur)
            .with_protocol_versions(accio_pc_securite::tls::VERSIONS)
            .map_err(|e| format!("TLS : {e}"))?
            .with_client_cert_verifier(verificateur)
            .with_cert_resolver(Arc::new(resolver));
        // Chaque connexion refait la poignée de main entière : l'appareil y est revérifié
        config.session_storage = Arc::new(rustls::server::NoServerSessionStorage {});
        config.send_tls13_tickets = 0;
        Ok(Arc::new(config))
    }
}

/// Nom de sélection seulement : la confiance reste fondée sur le certificat épinglé.
fn nom_identite(certificat: &[u8]) -> String {
    let empreinte = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, certificat);
    let hex: String = empreinte
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("accio.{}.{}", &hex[..32], &hex[32..])
}

struct IdentitesTls {
    principale: Arc<rustls::sign::CertifiedKey>,
    native: Option<(String, Arc<rustls::sign::CertifiedKey>)>,
}

impl std::fmt::Debug for IdentitesTls {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("IdentitesTls")
    }
}

impl IdentitesTls {
    fn nouveau(principale: &Identite, native: Option<&Identite>) -> Result<Self, String> {
        let fournisseur = rustls::crypto::aws_lc_rs::default_provider();
        let charger = |identite: &Identite| {
            rustls::sign::CertifiedKey::from_der(
                vec![identite.certificat.clone()],
                identite.cle.clone_key(),
                &fournisseur,
            )
            .map(Arc::new)
            .map_err(|e| format!("identité du PC : {e}"))
        };
        Ok(Self {
            principale: charger(principale)?,
            native: native
                .map(|i| charger(i).map(|cle| (nom_identite(&i.certificat), cle)))
                .transpose()?,
        })
    }
}

impl rustls::server::ResolvesServerCert for IdentitesTls {
    fn resolve(
        &self,
        hello: rustls::server::ClientHello<'_>,
    ) -> Option<Arc<rustls::sign::CertifiedKey>> {
        if let Some((nom, cle)) = &self.native
            && hello.server_name() == Some(nom.as_str())
        {
            return Some(Arc::clone(cle));
        }
        Some(Arc::clone(&self.principale))
    }
}

/// Serveur du canal : un fil d'écoute, un fil par connexion
pub struct Serveur {
    partage: Arc<Partage>,
    adresse: SocketAddr,
    fil: Mutex<Option<JoinHandle<()>>>,
}

impl Serveur {
    pub fn demarrer(
        hote: Arc<dyn Hote>,
        evenements: Arc<Evenements>,
        adresse: SocketAddr,
    ) -> Result<Self, String> {
        let ecoute =
            TcpListener::bind(adresse).map_err(|e| format!("port {} : {e}", adresse.port()))?;
        let adresse = ecoute.local_addr().map_err(|e| e.to_string())?;
        let partage = Arc::new(Partage {
            hote,
            evenements,
            arret: AtomicBool::new(false),
            connexions: AtomicUsize::new(0),
            version: Mutex::new(0),
            versions_choix: Mutex::new(HashMap::new()),
            refus: Mutex::new((None, 0)),
        });
        let p = Arc::clone(&partage);
        let fil = std::thread::spawn(move || ecouter(&p, &ecoute));
        Ok(Self {
            partage,
            adresse,
            fil: Mutex::new(Some(fil)),
        })
    }

    pub fn adresse(&self) -> SocketAddr {
        self.adresse
    }

    /// Ferme l'écoute ; les connexions se ferment dans les 250 ms (`ACCIO1`) ou à la fin de leur
    /// demande
    pub fn arreter(&self) {
        if self.partage.arret.swap(true, Ordering::AcqRel) {
            return;
        }
        // Réveille `accept`
        let mut reveil = self.adresse;
        if reveil.ip().is_unspecified() {
            reveil.set_ip(Ipv4Addr::LOCALHOST.into());
        }
        let _ = TcpStream::connect_timeout(&reveil, Duration::from_secs(1));
        if let Ok(mut f) = self.fil.lock()
            && let Some(f) = f.take()
        {
            let _ = f.join();
        }
    }
}

impl Drop for Serveur {
    fn drop(&mut self) {
        self.arreter();
    }
}

fn ecouter(p: &Arc<Partage>, ecoute: &TcpListener) {
    for flux in ecoute.incoming() {
        if p.arret.load(Ordering::Acquire) {
            return;
        }
        let Ok(sock) = flux else {
            std::thread::sleep(Duration::from_millis(50));
            continue;
        };
        if p.connexions.fetch_add(1, Ordering::AcqRel) >= CONNEXIONS_MAX {
            p.connexions.fetch_sub(1, Ordering::AcqRel);
            p.refuser("trop de connexions");
            continue;
        }
        let p = Arc::clone(p);
        std::thread::spawn(move || {
            servir(&p, sock);
            p.connexions.fetch_sub(1, Ordering::AcqRel);
        });
    }
}

fn servir(p: &Arc<Partage>, sock: TcpStream) {
    let debut = Instant::now();
    let _ = sock.set_nodelay(true);
    if sock.set_write_timeout(Some(DELAI_ECRITURE)).is_err()
        || sock.set_read_timeout(Some(DELAI_DEMANDE)).is_err()
    {
        return;
    }
    let mut premier = [0u8; 1];
    if !matches!(sock.peek(&mut premier), Ok(1)) {
        return;
    }
    // 0x16 : début d'une poignée de main TLS. Plus rien en clair, code manuel compris.
    if premier[0] == 0x16 {
        servir_tls(p, sock, debut);
    } else {
        p.refuser("demande en clair");
    }
}

// --- TLS ---

/// N'accepte que le certificat d'un appareil appairé au moteur et activé. Les signatures de la
/// poignée de main restent vérifiées par rustls avec la clé de ce certificat.
struct AppareilAppaire {
    hote: Arc<dyn Hote>,
    algorithmes: WebPkiSupportedAlgorithms,
}

impl std::fmt::Debug for AppareilAppaire {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AppareilAppaire")
    }
}

impl ClientCertVerifier for AppareilAppaire {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        certificat: &CertificateDer<'_>,
        _intermediaires: &[CertificateDer<'_>],
        _maintenant: UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        match self.hote.appareil(certificat.as_ref()) {
            Ok(Some(_)) => Ok(ClientCertVerified::assertion()),
            // Pendant une association, un appareil encore inconnu entre, pour la seule preuve
            // d'association (`servir_association`) ; la signature TLS de sa clé reste vérifiée.
            // De même quand une clé de propriétaire est connue : admission par cette clé seulement.
            Ok(None)
                if self.hote.association().is_some()
                    || self.hote.proprietaires().is_some_and(Registre::actif) =>
            {
                Ok(ClientCertVerified::assertion())
            }
            Ok(None) => Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::ApplicationVerificationFailure,
            )),
            Err(e) => Err(rustls::Error::General(e)),
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        certificat: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, certificat, signature, &self.algorithmes)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificat: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, certificat, signature, &self.algorithmes)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithmes.supported_schemes()
    }
}

/// Connexion TLS côté PC. Les lectures attendent au plus jusqu'à `fin`.
struct Canal {
    conn: ServerConnection,
    sock: TcpStream,
    fin: Instant,
}

enum Attente {
    Donnees,
    Rien,
    Fin,
}

fn delai_io(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}

impl Canal {
    /// Envoie ce que rustls a préparé
    fn vider(&mut self) -> io::Result<()> {
        let fin = Instant::now() + DELAI_ECRITURE;
        while self.conn.wants_write() {
            let reste = fin.saturating_duration_since(Instant::now());
            if reste.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            self.sock.set_write_timeout(Some(reste))?;
            self.conn.write_tls(&mut self.sock)?;
        }
        Ok(())
    }

    /// Lit des octets chiffrés, au plus jusqu'à `jusqua` ; `Ok(false)` : fin de la connexion
    fn recevoir(&mut self, jusqua: Instant) -> io::Result<bool> {
        self.vider()?;
        let reste = jusqua.saturating_duration_since(Instant::now());
        if reste.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.sock.set_read_timeout(Some(reste))?;
        match self.conn.read_tls(&mut self.sock) {
            Ok(0) => Ok(false),
            Ok(_) => {
                self.conn.process_new_packets().map_err(io::Error::other)?;
                Ok(true)
            }
            Err(e) if delai_io(&e) => Err(io::ErrorKind::TimedOut.into()),
            Err(e) => Err(e),
        }
    }

    fn poignee_de_main(&mut self) -> io::Result<()> {
        while self.conn.is_handshaking() {
            if !self.recevoir(self.fin)? {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
        }
        self.vider()
    }

    /// Attend des données au plus `duree`
    fn attendre(&mut self, duree: Duration) -> io::Result<Attente> {
        let jusqua = Instant::now() + duree;
        loop {
            let etat = self.conn.process_new_packets().map_err(io::Error::other)?;
            if etat.plaintext_bytes_to_read() > 0 {
                return Ok(Attente::Donnees);
            }
            if etat.peer_has_closed() {
                return Ok(Attente::Fin);
            }
            match self.recevoir(jusqua) {
                Ok(true) => {}
                Ok(false) => return Ok(Attente::Fin),
                Err(e) if e.kind() == io::ErrorKind::TimedOut => return Ok(Attente::Rien),
                Err(e) => return Err(e),
            }
        }
    }

    fn fermer(&mut self) {
        self.conn.send_close_notify();
        let _ = self.vider();
    }
}

impl Read for Canal {
    fn read(&mut self, tampon: &mut [u8]) -> io::Result<usize> {
        loop {
            match self.conn.reader().read(tampon) {
                Ok(n) => return Ok(n),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(e),
            }
            if !self.recevoir(self.fin)? {
                return Ok(0);
            }
        }
    }
}

impl Write for Canal {
    fn write(&mut self, octets: &[u8]) -> io::Result<usize> {
        self.conn.writer().write(octets)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.conn.writer().flush()?;
        self.vider()
    }
}

fn servir_tls(p: &Arc<Partage>, sock: TcpStream, debut: Instant) {
    let config = match p.config_tls() {
        Ok(c) => c,
        Err(e) => {
            p.refuser(&e);
            return;
        }
    };
    let conn = match ServerConnection::new(config) {
        Ok(c) => c,
        Err(e) => {
            p.refuser(&format!("TLS : {e}"));
            return;
        }
    };
    let mut canal = Canal {
        conn,
        sock,
        fin: debut + DELAI_DEMANDE,
    };
    if let Err(e) = canal.poignee_de_main() {
        // Certificat inconnu ou retiré, ou simple coupure : rien de plus au journal
        let texte = e.to_string();
        let raison = if texte.contains("ApplicationVerificationFailure") {
            "appareil inconnu ou retiré".to_owned()
        } else if texte.contains("NoKxGroupsInCommon") || texte.contains("UnsupportedVersion") {
            "client sans échange TLS 1.3 hybride post-quantique".to_owned()
        } else {
            format!("poignée de main TLS : {}", erreur_io(&e))
        };
        p.refuser(&raison);
        return;
    }
    // Défense en profondeur : le fournisseur n'admet déjà que les groupes hybrides.
    if let Err(e) = accio_pc_securite::tls::verifier_connexion(
        canal.conn.negotiated_key_exchange_group().map(|g| g.name()),
        canal.conn.protocol_version(),
    ) {
        p.refuser(&e);
        return;
    }
    let certificat = canal
        .conn
        .peer_certificates()
        .and_then(|c| c.first())
        .map(|c| c.as_ref().to_vec());
    let (appareil, pq) = match certificat.as_deref().map(|c| p.hote.appareil_pq(c)) {
        Some(Ok(Some(trouve))) => trouve,
        Some(Ok(None)) => {
            let en_cours = p.hote.association();
            let proprietaire = p.hote.proprietaires().is_some_and(Registre::actif);
            match certificat {
                Some(c) if en_cours.is_some() || proprietaire => {
                    servir_association(p, canal, en_cours.as_ref(), &c, None);
                }
                _ => p.refuser("appareil inconnu ou retiré"),
            }
            return;
        }
        _ => {
            p.refuser("appareil inconnu ou retiré");
            return;
        }
    };
    let certificat = certificat.unwrap_or_default();
    // Pendant une association, un appareil déjà appairé peut se réassocier (l'appli a oublié ce
    // PC) : préambule hybride exigé de tous.
    if let Some(en_cours) = p.hote.association() {
        servir_association(p, canal, Some(&en_cours), &certificat, Some((appareil, pq)));
        return;
    }
    let mut lecteur = BufReader::new(canal);
    match preambule_hybride(p, &mut lecteur, pq, false) {
        // Clé de propriétaire : préambule hybride exigé
        Ok(Some((e, true))) if e.starts_with(ENTETE_PROPRIETAIRE) => {
            servir_proprietaire(p, lecteur, Some(&appareil), &certificat, &e);
        }
        autre => servir_demande(
            p,
            lecteur,
            &appareil,
            &certificat,
            autre.map(|o| o.map(|(e, _)| e)),
        ),
    }
}

/// Demande ordinaire d'un appareil appairé, après le préambule hybride
fn servir_demande(
    p: &Arc<Partage>,
    mut lecteur: BufReader<Canal>,
    appareil: &str,
    certificat: &[u8],
    preambule: Result<Option<String>, String>,
) {
    let r = match preambule {
        Ok(Some(entete)) => demande(p, &mut lecteur, appareil, certificat, entete),
        // Sonde d'accessibilité ou PC refusé par l'appareil : simple fermeture, pas un refus.
        Ok(None) => Err("connexion fermée".into()),
        Err(e) => {
            p.refuser(&format!("{appareil} : {e}"));
            lecteur.get_mut().fermer();
            return;
        }
    };
    let canal = lecteur.get_mut();
    canal.fermer();
    if let Err(e) = r {
        p.hote.journal(&format!(
            "Collage : échange avec {appareil} interrompu ({e})"
        ));
    }
}

/// Entête de la preuve hybride, suivi de la taille de son corps
const ENTETE_PREUVE: &str = "ACCIOPQ1 ";

/// La valeur exportée de cette connexion TLS, que signent les preuves hybrides.
fn exportateur(conn: &ServerConnection) -> Result<[u8; preuve::EXPORTATEUR], String> {
    conn.export_keying_material([0u8; preuve::EXPORTATEUR], preuve::ETIQUETTE, None)
        .map_err(|e| format!("exportateur TLS : {e}"))
}

/// Préambule de la preuve hybride ([`accio_pc_securite::preuve`]), puis l'entête de la demande.
///
/// L'appli commence par `ACCIOPQ1 <octets>` et sa preuve ML-DSA-87. Le PC répond de même :
/// un octet ([`Retenue`] : ce qu'il retient de cette clé), puis sa propre preuve s'il a une
/// identité ML-DSA-87. Vient ensuite la demande habituelle. Un appareil dont l'identité
/// ML-DSA-87 est confirmée doit toujours prouver : sa clé classique seule ne suffit plus. Un
/// appareil qui n'en a pas encore passe sans préambule (transition, anciennes applis), sauf si
/// la preuve est `exigee` (association). Une fermeture propre avant une ligne (sonde
/// d'accessibilité de l'appli) rend `None`.
fn preambule_hybride(
    p: &Arc<Partage>,
    lecteur: &mut BufReader<Canal>,
    pq: IdentitePq,
    exigee: bool,
) -> Result<Option<(String, bool)>, String> {
    let Some(entete) = lire_ligne(lecteur, ENTETE_MAX)? else {
        return Ok(None);
    };
    let Some(taille) = entete.strip_prefix(ENTETE_PREUVE) else {
        if let IdentitePq::Confirmee(_) = pq {
            return Err("preuve post-quantique absente pour un appareil passé à ML-DSA-87".into());
        }
        if exigee {
            return Err("preuve post-quantique absente".into());
        }
        return Ok(Some((entete, false)));
    };
    let taille = taille
        .parse::<usize>()
        .ok()
        .filter(|n| *n <= Preuve::MAX && taille.bytes().all(|b| b.is_ascii_digit()))
        .ok_or("taille de preuve refusée")?;
    let corps = lire_corps(lecteur, taille)?;
    let recue = Preuve::decoder(&corps)?;
    let ex = exportateur(&lecteur.get_ref().conn)?;
    let empreinte = preuve::empreinte(&recue.certificat);
    let retenue = match pq {
        IdentitePq::Confirmee(attendue) => {
            preuve::verifier(&recue, &attendue, Role::Appareil, &ex)?;
            Retenue::Confirmee
        }
        IdentitePq::EnAttente(attendue) if attendue == empreinte => {
            preuve::verifier(&recue, &attendue, Role::Appareil, &ex)?;
            Retenue::EnAttente
        }
        // Clé pas encore retenue : signature vérifiée, sans engagement du PC.
        _ => {
            preuve::verifier_signature(&recue, Role::Appareil, &ex)?;
            Retenue::Non
        }
    };
    let signataire = p
        .hote
        .identite_native()
        .and_then(|i| i.mldsa.clone())
        .or_else(|| p.hote.identite().ok().and_then(|i| i.mldsa.clone()));
    let mut reponse = vec![retenue as u8];
    if let Some(s) = signataire {
        reponse.extend(s.prouver(Role::Pc, &ex)?.encoder());
    }
    let canal = lecteur.get_mut();
    canal
        .write_all(format!("{ENTETE_PREUVE}{}\n", reponse.len()).as_bytes())
        .and_then(|()| canal.write_all(&reponse))
        .and_then(|()| canal.flush())
        .map_err(|e| erreur_io(&e))?;
    Ok(lire_ligne(lecteur, ENTETE_MAX)?.map(|e| (e, true)))
}

/// Entête de la preuve d'association v3, suivi de la preuve en hexadécimal
const ENTETE_ASSOCIATION: &str = "ACCIOASSOC3 ";

/// Association v3 ([`accio_pc_securite::association`]) : un appareil encore inconnu du moteur
/// prouve, sur cette connexion à échange hybride, qu'il a vu le QR code. Préambule hybride
/// exigé, puis `ACCIOASSOC3 <preuve>`. Le PC approuve alors la demande d'appairage de ce même
/// certificat et répond `ACCIOASSOC3 <sa preuve>`, ou `ACCIOASSOC3 refus`. Ou bien
/// `ACCIOCODE2` : le code manuel ([`servir_code`]). Rien d'autre n'est servi à un appareil
/// inconnu avant son approbation. Un appareil déjà appairé (`connu`) passe par ici pendant
/// l'association : préambule exigé, puis réassociation, code manuel ou demande ordinaire.
fn servir_association(
    p: &Arc<Partage>,
    canal: Canal,
    en_cours: Option<&Arc<EnCours>>,
    certificat: &[u8],
    connu: Option<(String, IdentitePq)>,
) {
    let mut lecteur = BufReader::new(canal);
    let pq = connu.as_ref().map_or(IdentitePq::Aucune, |(_, pq)| *pq);
    let (entete, issue) = match preambule_hybride(p, &mut lecteur, pq, true) {
        // Sonde : simple fermeture
        Ok(None) => (ENTETE_ASSOCIATION, Ok(None)),
        Ok(Some((e, _))) if e.starts_with(ENTETE_PROPRIETAIRE) => {
            let appareil = connu.as_ref().map(|(a, _)| a.as_str());
            servir_proprietaire(p, lecteur, appareil, certificat, &e);
            return;
        }
        Ok(Some((e, _))) if e == code_manuel::ENTETE => {
            let entete = code_manuel::ENTETE;
            (entete, servir_code(p, &mut lecteur).map(|()| None))
        }
        Ok(Some((e, _))) => match (&connu, en_cours) {
            (Some((appareil, _)), _) if !e.starts_with(ENTETE_ASSOCIATION) => {
                servir_demande(p, lecteur, appareil, certificat, Ok(Some(e)));
                return;
            }
            (_, Some(en_cours)) => (
                ENTETE_ASSOCIATION,
                prouver_association(
                    p,
                    &mut lecteur,
                    en_cours,
                    certificat,
                    connu.as_ref().map(|(a, _)| a.as_str()),
                    &e,
                ),
            ),
            (_, None) => (ENTETE_ASSOCIATION, Err("appareil inconnu ou retiré".into())),
        },
        Err(e) => (ENTETE_ASSOCIATION, Err(e)),
    };
    let reponse = match &issue {
        Ok(Some(preuve_pc)) => format!("{ENTETE_ASSOCIATION}{}\n", hex(preuve_pc)),
        Ok(None) => String::new(),
        Err(_) => format!("{} refus\n", entete.trim_end()),
    };
    let canal = lecteur.get_mut();
    if !reponse.is_empty() {
        let _ = canal
            .write_all(reponse.as_bytes())
            .and_then(|()| canal.flush());
    }
    canal.fermer();
    if let Err(e) = issue {
        p.refuser(&format!("association : {e}"));
    }
}

/// Code manuel ([`crate::code_manuel`]), après le préambule hybride : le PC envoie le sel du
/// code, l'appli sa preuve, puis le PC la sienne et ce que porte le QR code. Les refus prévus
/// (aucun code, code faux, annulé) sont des réponses, pas des erreurs.
fn servir_code(p: &Arc<Partage>, lecteur: &mut BufReader<Canal>) -> Result<(), String> {
    let entete = code_manuel::ENTETE;
    let Some(code) = p.hote.code_manuel() else {
        return ecrire(lecteur, &format!("{entete} aucun\n"));
    };
    ecrire(lecteur, &format!("{entete} {}\n", hex(code.sel())))?;
    // Argon2id sur l'appareil : le temps de le calculer
    lecteur.get_mut().fin = Instant::now() + DELAI_CODE;
    let ligne = lire_ligne(lecteur, ENTETE_MAX)?.ok_or("échange du code manuel coupé")?;
    let recue = ligne
        .strip_prefix(entete)
        .and_then(|r| r.strip_prefix(' '))
        .and_then(hex_preuve)
        .ok_or("preuve du code manuel illisible")?;
    let ex = lecteur
        .get_ref()
        .conn
        .export_keying_material(
            [0u8; association::EXPORTATEUR],
            code_manuel::ETIQUETTE,
            None,
        )
        .map_err(|e| format!("exportateur TLS : {e}"))?;
    if !p
        .hote
        .code_manuel()
        .is_some_and(|actif| Arc::ptr_eq(&actif, &code))
    {
        return ecrire(lecteur, &format!("{entete} aucun\n"));
    }
    match code.verifier(&ex, &recue) {
        Issue::Reussi => {
            let (preuve_pc, contenu) = code.reponse(&ex);
            let mut reponse = format!("{entete} {}\n", hex(&preuve_pc)).into_bytes();
            reponse.extend_from_slice(contenu);
            reponse.push(b'\n');
            let canal = lecteur.get_mut();
            canal
                .write_all(&reponse)
                .and_then(|()| canal.flush())
                .map_err(|e| erreur_io(&e))?;
            p.hote
                .journal("Association : code manuel prouvé, appairage attendu");
        }
        Issue::Faux { restants } => {
            ecrire(lecteur, &format!("{entete} faux {restants}\n"))?;
            p.hote.journal(&format!(
                "Association : code manuel faux, {restants} essais restants"
            ));
        }
        Issue::Annule => {
            // Même si le client se déconnecte avant de recevoir le refus.
            p.hote.code_annule(&code);
            p.hote.journal(&format!(
                "Association : code manuel annulé après {} preuves fausses",
                code_manuel::ESSAIS_MAX
            ));
            ecrire(lecteur, &format!("{entete} annule\n"))?;
        }
        Issue::Indisponible => ecrire(lecteur, &format!("{entete} aucun\n"))?,
    }
    Ok(())
}

fn ecrire(lecteur: &mut BufReader<Canal>, texte: &str) -> Result<(), String> {
    let canal = lecteur.get_mut();
    canal
        .write_all(texte.as_bytes())
        .and_then(|()| canal.flush())
        .map_err(|e| erreur_io(&e))
}

fn hex(octets: &[u8]) -> String {
    octets.iter().map(|b| format!("{b:02x}")).collect()
}

/// La preuve du PC si l'appareil a prouvé l'association et que sa demande est approuvée, ou
/// qu'il est déjà appairé (`connu`, son nom).
fn prouver_association(
    p: &Arc<Partage>,
    lecteur: &mut BufReader<Canal>,
    en_cours: &Arc<EnCours>,
    certificat: &[u8],
    connu: Option<&str>,
    entete: &str,
) -> Result<Option<[u8; association::PREUVE]>, String> {
    let recue = entete
        .strip_prefix(ENTETE_ASSOCIATION)
        .ok_or("appareil inconnu ou retiré")?;
    let recue = hex_preuve(recue).ok_or("preuve d'association illisible")?;
    let ex = lecteur
        .get_ref()
        .conn
        .export_keying_material(
            [0u8; association::EXPORTATEUR],
            association::ETIQUETTE,
            None,
        )
        .map_err(|e| format!("exportateur TLS : {e}"))?;
    if !en_cours.cle().verifier(Role::Appareil, &ex, &recue) {
        p.hote.preuve_association_fausse(en_cours);
        return Err("preuve d'association fausse".into());
    }
    // Déjà pleinement autorisé : le moteur accorde sa demande sans attente, rien à approuver.
    if let Some(appareil) = connu {
        p.hote.reprendre_association(en_cours, appareil)?;
        return Ok(Some(en_cours.cle().preuve(Role::Pc, &ex)));
    }
    let fin = Instant::now() + ATTENTE_DEMANDE;
    loop {
        if p.hote
            .approuver_association(en_cours, certificat)?
            .is_some()
        {
            return Ok(Some(en_cours.cle().preuve(Role::Pc, &ex)));
        }
        if Instant::now() >= fin {
            return Err("demande d'appairage absente du moteur".into());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Entête des demandes de clé de propriétaire, suivi de la demande
const ENTETE_PROPRIETAIRE: &str = "ACCIOPROP1 ";

/// Clé de propriétaire ([`accio_pc_securite::proprietaire`]), après le préambule hybride :
/// `attestation` et `admettre` pour un téléphone encore inconnu ; `enregistrer`, `appareils`,
/// `retirer` et `remplacer` pour un appareil appairé (`connu`, son nom). Une demande par
/// connexion. Refus : `ACCIOPROP1 refus`.
fn servir_proprietaire(
    p: &Arc<Partage>,
    mut lecteur: BufReader<Canal>,
    connu: Option<&str>,
    certificat: &[u8],
    entete: &str,
) {
    if let Err(e) = proprietaire_demande(p, &mut lecteur, connu, certificat, entete) {
        let _ = ecrire(&mut lecteur, "ACCIOPROP1 refus\n");
        p.refuser(&format!("clé de propriétaire : {e}"));
    }
    lecteur.get_mut().fermer();
}

/// Identité que le propriétaire atteste : empreinte du certificat ML-DSA-87 que le PC prouve
/// au préambule, et empreinte du certificat du moteur (celle du QR code).
fn identite_attestee(p: &Arc<Partage>) -> Result<([u8; 32], [u8; 32]), String> {
    let identite = match p.hote.identite_native().filter(|i| i.mldsa.is_some()) {
        Some(i) => i,
        None => p.hote.identite()?,
    };
    let pq = identite
        .mldsa
        .as_ref()
        .ok_or("PC sans identité ML-DSA-87")?
        .empreinte();
    Ok((pq, preuve::empreinte(&identite.certificat)))
}

fn octets_hex(texte: Option<&&str>) -> Result<[u8; 32], String> {
    texte
        .and_then(|t| hex_preuve(t))
        .ok_or_else(|| "identifiant illisible".into())
}

fn taille_attendue(texte: Option<&&str>, attendue: usize) -> Result<usize, String> {
    texte
        .and_then(|t| t.parse::<usize>().ok())
        .filter(|n| *n == attendue)
        .ok_or_else(|| "taille refusée".into())
}

fn proprietaire_demande(
    p: &Arc<Partage>,
    lecteur: &mut BufReader<Canal>,
    connu: Option<&str>,
    certificat: &[u8],
    entete: &str,
) -> Result<(), String> {
    use proprietaire::{CLE, SIGNATURE};
    let registre = p
        .hote
        .proprietaires()
        .ok_or("clés de propriétaire indisponibles")?;
    let ex = lecteur
        .get_ref()
        .conn
        .export_keying_material(
            [0u8; proprietaire::EXPORTATEUR],
            proprietaire::ETIQUETTE,
            None,
        )
        .map_err(|e| format!("exportateur TLS : {e}"))?;
    let appareil = preuve::empreinte(certificat);
    let mots: Vec<&str> = entete.split(' ').collect();
    match (mots.get(1).copied(), connu) {
        (Some("attestation"), _) => {
            let id = octets_hex(mots.get(2))?;
            let Some(attestation) = registre.attestation(&id) else {
                return ecrire(lecteur, "ACCIOPROP1 inconnu\n");
            };
            let (_, moteur) = identite_attestee(p)?;
            let pc = json!({"nom": p.hote.pc().get("nom").cloned().unwrap_or(Value::Null),
                "empreinte": hex(&moteur)});
            let mut reponse =
                format!("ACCIOPROP1 attestation {}\n", attestation.len()).into_bytes();
            reponse.extend_from_slice(&attestation);
            reponse.extend_from_slice(pc.to_string().as_bytes());
            reponse.push(b'\n');
            envoyer(lecteur, &reponse)
        }
        (Some("admettre"), None) => {
            let id = octets_hex(mots.get(2))?;
            let signature = lire_corps(lecteur, taille_attendue(mots.get(3), SIGNATURE)?)?;
            let cle = registre.cle(&id).ok_or("propriétaire inconnu")?;
            proprietaire::verifier(&cle, Acte::Admission, &ex, &appareil, &signature)?;
            // Retiré de ce PC : seule une association depuis le PC le fait revenir. La réponse le
            // dit, à un appareil qui a déjà prouvé la clé de propriétaire.
            if registre.retire(&appareil) {
                p.hote
                    .journal("Clé de propriétaire : appareil retiré de ce PC, admission refusée");
                return ecrire(lecteur, "ACCIOPROP1 retire\n");
            }
            let nom_demande = proprietaire::nom_demande(&appareil);
            let fin = Instant::now() + ATTENTE_DEMANDE;
            let nom = loop {
                if let Some(nom) = p.hote.admettre(&nom_demande, certificat)? {
                    break nom;
                }
                if Instant::now() >= fin {
                    return Err("demande d'accès absente du moteur".into());
                }
                std::thread::sleep(Duration::from_millis(200));
            };
            registre.ajouter_appareil(&id, &appareil)?;
            p.hote
                .journal(&format!("Clé de propriétaire : {nom} admis sur ce PC"));
            ecrire(lecteur, "ACCIOPROP1 ok\n")
        }
        (Some("enregistrer"), Some(nom)) => {
            let corps = lire_corps(lecteur, taille_attendue(mots.get(2), CLE + SIGNATURE)?)?;
            let (cle, attestation) = corps.split_at(CLE);
            let (pq, moteur) = identite_attestee(p)?;
            proprietaire::verifier(cle, Acte::Attestation, &pq, &moteur, attestation)?;
            registre.enregistrer(cle, attestation, &appareil)?;
            p.hote
                .journal(&format!("Clé de propriétaire enregistrée par {nom}"));
            ecrire(lecteur, "ACCIOPROP1 ok\n")
        }
        (Some("appareils"), Some(_)) => {
            let id = octets_hex(mots.get(2))?;
            let siens = registre.appareils(&id);
            let moi = hex(&appareil);
            if !siens.contains(&moi) {
                return Err("appareil d'un autre propriétaire".into());
            }
            let liste: Vec<Value> = p
                .hote
                .appareils()
                .into_iter()
                .filter(|(e, _, _)| siens.contains(e))
                .map(|(e, nom, derniere)| {
                    json!({"id": e, "nom": nom, "derniere_connexion": derniere, "moi": e == moi})
                })
                .collect();
            let corps = Value::Array(liste).to_string();
            let mut reponse = format!("ACCIOPROP1 appareils {}\n", corps.len()).into_bytes();
            reponse.extend_from_slice(corps.as_bytes());
            envoyer(lecteur, &reponse)
        }
        (Some("retirer"), Some(nom)) => {
            let id = octets_hex(mots.get(2))?;
            let cible = octets_hex(mots.get(3))?;
            let signature = lire_corps(lecteur, taille_attendue(mots.get(4), SIGNATURE)?)?;
            let cle = registre.cle(&id).ok_or("propriétaire inconnu")?;
            proprietaire::verifier(&cle, Acte::Retrait, &ex, &cible, &signature)?;
            let cible = hex(&cible);
            if !registre.appareils(&id).contains(&cible) {
                // Inconnu de ce PC : noté comme retiré, pour qu'une clé parvenue encore à un
                // téléphone perdu ne l'y fasse jamais admettre. L'appareil d'un autre
                // propriétaire, ou appairé ici sans clé, n'est pas touché.
                let appaire = p.hote.appareils().iter().any(|(e, _, _)| *e == cible);
                if appaire || registre.lie(&cible) {
                    return Err("appareil d'un autre propriétaire".into());
                }
                registre.oublier_appareil(&cible)?;
                p.hote.journal(&format!(
                    "Appareil inconnu de ce PC noté comme retiré depuis {nom}"
                ));
                return ecrire(lecteur, "ACCIOPROP1 inconnu\n");
            }
            p.hote.retirer(&cible)?;
            registre.oublier_appareil(&cible)?;
            p.hote.journal(&format!(
                "Appareil retiré depuis {nom} avec la clé de propriétaire"
            ));
            ecrire(lecteur, "ACCIOPROP1 ok\n")
        }
        (Some("remplacer"), Some(nom)) => {
            let id = octets_hex(mots.get(2))?;
            let corps = lire_corps(lecteur, taille_attendue(mots.get(3), CLE + 2 * SIGNATURE)?)?;
            let (nouvelle, reste) = corps.split_at(CLE);
            let (attestation, signature) = reste.split_at(SIGNATURE);
            let ancienne = registre.cle(&id).ok_or("propriétaire inconnu")?;
            let nouvel_id = proprietaire::identifiant(nouvelle);
            proprietaire::verifier(&ancienne, Acte::Remplacement, &ex, &nouvel_id, signature)?;
            let (pq, moteur) = identite_attestee(p)?;
            proprietaire::verifier(nouvelle, Acte::Attestation, &pq, &moteur, attestation)?;
            registre.remplacer(&id, nouvelle, attestation)?;
            p.hote
                .journal(&format!("Clé de propriétaire remplacée depuis {nom}"));
            ecrire(lecteur, "ACCIOPROP1 ok\n")
        }
        _ => Err("demande refusée".into()),
    }
}

/// 64 chiffres hexadécimaux en 32 octets
fn hex_preuve(texte: &str) -> Option<[u8; association::PREUVE]> {
    if texte.len() != 2 * association::PREUVE || !texte.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let mut octets = [0u8; association::PREUVE];
    for (i, o) in octets.iter_mut().enumerate() {
        *o = u8::from_str_radix(texte.get(2 * i..2 * i + 2)?, 16).ok()?;
    }
    Some(octets)
}

fn lire_corps(lecteur: &mut impl Read, taille: usize) -> Result<Vec<u8>, String> {
    if taille > TEXTE_MAX {
        return Err("taille refusée".into());
    }
    let mut octets = vec![0; taille];
    lecteur.read_exact(&mut octets).map_err(|e| erreur_io(&e))?;
    Ok(octets)
}

fn decoder_entete(entete: &str) -> Result<(&str, Option<usize>), String> {
    match entete.split_once(' ') {
        None if matches!(entete, "MBCOPY1" | "MBSEQ1" | "MBQUIT1" | "ACCIO1") => Ok((entete, None)),
        Some((nom @ ("MBCLIP1" | "MBDIAG1"), taille))
            if !taille.is_empty() && taille.bytes().all(|b| b.is_ascii_digit()) =>
        {
            taille
                .parse::<usize>()
                .ok()
                .filter(|n| *n <= TEXTE_MAX)
                .map(|n| (nom, Some(n)))
                .ok_or_else(|| "taille refusée".into())
        }
        _ => Err("demande inconnue ou mal formée".into()),
    }
}

fn demande(
    p: &Arc<Partage>,
    lecteur: &mut BufReader<Canal>,
    appareil: &str,
    certificat: &[u8],
    entete: String,
) -> Result<(), String> {
    let session = p.evenements.session.load(Ordering::Acquire);
    let (nom, taille) = decoder_entete(&entete)?;
    let hote = &p.hote;
    let console = if matches!(nom, "MBCLIP1" | "MBCOPY1" | "MBSEQ1") {
        p.evenements.verifier_presse_papiers(session)?;
        Some(hote.session_presse_papiers()?)
    } else {
        None
    };
    let verifier_session = || {
        p.evenements.verifier_presse_papiers(session)?;
        if Some(hote.session_presse_papiers()?) != console {
            return Err("Session de console modifiée.".to_owned());
        }
        Ok(())
    };
    match (nom, taille) {
        ("MBCLIP1", Some(n)) => {
            let octets = lire_corps(lecteur, n)?;
            verifier_session()?;
            let texte =
                vers_crlf(std::str::from_utf8(&octets).map_err(|_| "texte UTF-8 invalide")?);
            hote.presse_papiers().ecrire(&texte)?;
            envoyer(lecteur, b"OK\n")?;
            hote.journal(&format!(
                "Collage : texte reçu de {appareil}, {} caractères",
                texte.chars().count()
            ));
        }
        ("MBCOPY1", None) => {
            verifier_session()?;
            let texte = hote.presse_papiers().lire()?.replace("\r\n", "\n");
            if texte.len() > TEXTE_MAX {
                return Err("presse-papiers trop long".into());
            }
            let mut reponse = format!("MBTEXT {}\n", texte.len()).into_bytes();
            reponse.extend_from_slice(texte.as_bytes());
            verifier_session()?;
            envoyer(lecteur, &reponse)?;
            hote.journal(&format!(
                "Collage : presse-papiers envoyé à {appareil}, {} caractères",
                texte.chars().count()
            ));
        }
        ("MBSEQ1", None) => {
            verifier_session()?;
            let n = hote.presse_papiers().sequence()?;
            envoyer(lecteur, format!("MBSEQ {n}\n").as_bytes())?;
        }
        ("MBQUIT1", None) => {
            // Relire la révocation immédiatement avant cette action, après la poignée TLS.
            if hote.appareil(certificat)?.is_none() {
                return Err("appareil révoqué".into());
            }
            match hote.fermer_bureau() {
                Ok(true) => envoyer(lecteur, b"OK\n")?,
                Ok(false) => envoyer(lecteur, b"HISTORIQUE\n")?,
                Err(e) => {
                    hote.journal(&format!("Fermeture de session incomplète : {e}"));
                    envoyer(lecteur, b"ERREUR\n")?;
                }
            }
        }
        ("MBDIAG1", Some(n)) => {
            if !hote
                .offre()
                .negocier(&Offre::socle())
                .is_ok_and(|a| a.permet("diagnostic"))
            {
                return Err("Diagnostic indisponible dans ce mode.".into());
            }
            let octets = lire_corps(lecteur, n)?;
            hote.rapport(appareil, &octets)?;
            envoyer(lecteur, b"OK\n")?;
            hote.journal(&format!(
                "Collage : rapport de l'appli reçu de {appareil} ({n} octets)"
            ));
        }
        ("ACCIO1", None) => synchroniser(p, lecteur, appareil, certificat)?,
        _ => return Err("demande inconnue".into()),
    }
    Ok(())
}

fn envoyer(lecteur: &mut BufReader<Canal>, octets: &[u8]) -> Result<(), String> {
    let canal = lecteur.get_mut();
    canal
        .write_all(octets)
        .and_then(|()| canal.flush())
        .map_err(|e| erreur_io(&e))
}

fn envoyer_json(lecteur: &mut BufReader<Canal>, message: &Value) -> Result<(), String> {
    let mut ligne = message.to_string().into_bytes();
    ligne.push(b'\n');
    envoyer(lecteur, &ligne)
}

/// Texte venu de l'iPhone : fins de ligne de Windows
fn vers_crlf(texte: &str) -> String {
    texte.replace("\r\n", "\n").replace('\n', "\r\n")
}

// --- Messages versionnés (`ACCIO1`) ---

fn texte_possibilite(p: Possibilite) -> &'static str {
    match p {
        Possibilite::Possible => "ok",
        Possibilite::AucunEcran => "aucun_ecran",
        Possibilite::Impossible => "impossible",
    }
}

/// Ce que l'écran sait faire, relevé seulement
fn ecran_releve(hote: &dyn Hote) -> Option<EtatEcran> {
    hote.ecran().filter(|e| e.releve > 0)
}

/// Mode appliqué pour un choix, et la raison d'un repli (`aucun_ecran`, `impossible`).
/// Écran pas encore relevé : le choix tel quel.
fn applique(ecran: Option<&EtatEcran>, choix: Mode) -> (Mode, Option<&'static str>) {
    match ecran {
        None => (choix, None),
        Some(e) => {
            let (mode, _) = e.appliquer(choix);
            let raison = (mode != choix).then(|| texte_possibilite(e.possibilite(choix)));
            (mode, raison)
        }
    }
}

/// `ecran.modes`, sans `type` ni `version`
fn vue_ecran(hote: &dyn Hote, appareil: &str) -> Value {
    let ecran = ecran_releve(hote);
    let modes: Map<String, Value> = ecran
        .as_ref()
        .map(|e| {
            e.modes()
                .into_iter()
                .map(|(m, p)| (m.texte().to_owned(), json!(texte_possibilite(p))))
                .collect()
        })
        .unwrap_or_default();
    // Définition de l'écran du PC, si connue
    let dimension = |d: fn(&EtatEcran) -> u32| ecran.as_ref().map(d).filter(|d| *d > 0);
    json!({
        "modes": modes,
        "largeur": dimension(|e| e.largeur),
        "hauteur": dimension(|e| e.hauteur),
        "choix": hote.choix(appareil).map(Mode::texte),
    })
}

fn synchroniser(
    p: &Arc<Partage>,
    lecteur: &mut BufReader<Canal>,
    appareil: &str,
    certificat: &[u8],
) -> Result<(), String> {
    let hote = p.hote.as_ref();
    lecteur.get_mut().fin = Instant::now() + DELAI_DEMANDE;
    let premier = lire_ligne(lecteur, MESSAGE_MAX)?.ok_or("connexion fermée")?;
    let premier: Value = serde_json::from_str(&premier).unwrap_or(Value::Null);
    let (bonjour, accord) =
        match messages::bonjour(&hote.offre(), &premier, env!("CARGO_PKG_VERSION"), appareil) {
            Ok(resultat) => resultat,
            Err(refus) => return envoyer_json(lecteur, &refus),
        };
    envoyer_json(lecteur, &bonjour)?;
    let version_appli = premier.get("appli").and_then(Value::as_str).unwrap_or("?");
    hote.journal(&format!(
        "Collage : {appareil} synchronisé (appli {version_appli})"
    ));
    hote.actualiser_ecran();

    let mut envoye_pc = Value::Null;
    let mut envoye_ecran = Value::Null;
    let mut evenement_vu = p.evenements.dernier();
    let mut dernier_message = Instant::now();
    let mut verifie = Instant::now();
    loop {
        // Ce qui a changé depuis le dernier envoi
        let pc = hote.pc();
        if accord.permet("etat") && pc != envoye_pc {
            envoyer_json(lecteur, &avec_version("pc.etat", p.version(), &pc))?;
            envoye_pc = pc;
        }
        let ecran = vue_ecran(hote, appareil);
        if accord.permet("ecran_modes") && ecran != envoye_ecran {
            envoyer_json(lecteur, &avec_version("ecran.modes", p.version(), &ecran))?;
            envoye_ecran = ecran;
        }
        for e in p.evenements.depuis(&mut evenement_vu) {
            if accord.permet("evenements_session") {
                envoyer_json(lecteur, &messages::evenement(e))?;
            }
        }
        if p.arret.load(Ordering::Acquire) {
            return Ok(());
        }
        if verifie.elapsed() >= REVERIFICATION {
            verifie = Instant::now();
            if !matches!(hote.appareil(certificat), Ok(Some(_))) {
                hote.journal(&format!("Collage : {appareil} retiré, connexion fermée"));
                return Ok(());
            }
        }
        // Un message de l'appli ?
        if lecteur.buffer().is_empty() {
            match lecteur
                .get_mut()
                .attendre(SONDAGE)
                .map_err(|e| erreur_io(&e))?
            {
                Attente::Donnees => {}
                Attente::Rien => {
                    if dernier_message.elapsed() > SILENCE_MAX {
                        return Ok(());
                    }
                    continue;
                }
                Attente::Fin => return Ok(()),
            }
        }
        lecteur.get_mut().fin = Instant::now() + DELAI_DEMANDE;
        let Some(ligne) = lire_ligne(lecteur, MESSAGE_MAX)? else {
            return Ok(());
        };
        dernier_message = Instant::now();
        let reponse = traiter(p, appareil, &ligne, &accord);
        envoyer_json(lecteur, &reponse)?;
    }
}

/// Réponse à un message de l'appli
fn traiter(p: &Partage, appareil: &str, ligne: &str, accord: &Accord) -> Value {
    let Ok(message) = serde_json::from_str::<Value>(ligne) else {
        return json!({"type": "erreur", "erreur": "illisible"});
    };
    let id = message.get("id").cloned().unwrap_or(Value::Null);
    match serde_json::from_value::<messages::Commande>(message) {
        Ok(messages::Commande::Ping { id }) => messages::pong(&id),
        Ok(messages::Commande::Choix {
            id,
            mode,
            version,
            taille,
        }) => {
            if !accord.permet("ecran_modes") {
                return messages::erreur(&id, "capacite_absente");
            }
            // Les anciens clients ne transmettent pas leur définition.
            // La réponse de sélection conserve alors sa forme d’origine.
            let Some(taille) = taille else {
                return choisir(p, appareil, &id, mode, version);
            };
            let hote = p.hote.as_ref();
            let ecran = ecran_releve(hote)
                .filter(|e| e.ecrans_pc > 0)
                .map(|e| [e.largeur, e.hauteur]);
            let cible = match hote
                .image()
                .and_then(|image| image.definition(taille, ecran))
            {
                Ok(cible) => cible,
                Err(code) => return messages::erreur(&id, code),
            };
            let mut r = choisir(p, appareil, &id, mode, version);
            if r["type"] == "ecran.choix" && r["ignore"] != true && r["choix"] == r["mode"] {
                r["taille"] = json!(cible);
            }
            r
        }
        Ok(messages::Commande::Inconnue) => messages::erreur(&id, "inconnu"),
        Err(_) => messages::erreur(&id, "illisible"),
    }
}
/// Garde le choix s'il n'est pas plus ancien que le dernier accepté ; répond avec le mode qui
/// sera appliqué au début de la prochaine session
fn choisir(p: &Partage, appareil: &str, id: &Value, mode: Mode, version: u64) -> Value {
    let hote = p.hote.as_ref();
    let Ok(mut versions) = p.versions_choix.lock() else {
        return json!({"type": "erreur", "id": id, "erreur": "indisponible"});
    };
    let gardee = versions.get(appareil).copied();
    let en_retard = gardee.is_some_and(|g| version < g);
    let (choix, version) = if en_retard {
        (
            hote.choix(appareil).unwrap_or(mode),
            gardee.unwrap_or(version),
        )
    } else {
        if let Err(e) = hote.garder_choix(appareil, mode) {
            hote.journal(&format!("Collage : choix de l'écran non gardé ({e})"));
            return json!({"type": "erreur", "id": id, "erreur": "indisponible"});
        }
        versions.insert(appareil.to_owned(), version);
        (mode, version)
    };
    drop(versions);
    let ecran = ecran_releve(hote);
    let (applique, raison) = applique(ecran.as_ref(), choix);
    let mut r = json!({
        "type": "ecran.choix",
        "id": id,
        "choix": choix.texte(),
        "mode": applique.texte(),
        "raison": raison,
        "version": version,
    });
    if en_retard {
        r["ignore"] = json!(true);
    } else {
        hote.journal(&format!(
            "Collage : écran « {} » choisi par {appareil}",
            choix.texte()
        ));
    }
    r
}

// --- Outils ---

/// Lit une ligne (sans `\n` ni `\r`) d'au plus `max` octets. `None` : fin de la connexion.
pub fn lire_ligne(lecture: &mut impl BufRead, max: usize) -> Result<Option<String>, String> {
    let mut octets = Vec::new();
    let limite = u64::try_from(max).unwrap_or(u64::MAX).saturating_add(1);
    let n = lecture
        .take(limite)
        .read_until(b'\n', &mut octets)
        .map_err(|e| erreur_io(&e))?;
    if n == 0 {
        return Ok(None);
    }
    if octets.last() != Some(&b'\n') {
        return Err(if octets.len() > max {
            "ligne trop longue".into()
        } else {
            "connexion coupée".into()
        });
    }
    octets.pop();
    if octets.last() == Some(&b'\r') {
        octets.pop();
    }
    String::from_utf8(octets)
        .map(Some)
        .map_err(|_| "ligne illisible".into())
}

fn erreur_io(e: &io::Error) -> String {
    if delai_io(e) {
        "délai dépassé".into()
    } else {
        e.to_string()
    }
}

// --- Client (client d'essai et tests) ---

/// Client du canal, comme l'appli Accio PC : épingle le certificat du PC, présente le sien
pub mod client {
    use std::io::{BufReader, Read, Write};
    use std::net::{SocketAddr, TcpStream};
    use std::sync::Arc;
    use std::time::Duration;

    use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
    use rustls::{
        ClientConfig, ClientConnection, DigitallySignedStruct, SignatureScheme, StreamOwned,
    };

    pub type Flux = StreamOwned<ClientConnection, TcpStream>;

    pub fn connecter(
        adresse: SocketAddr,
        certificat_pc: CertificateDer<'static>,
        certificat: CertificateDer<'static>,
        cle: PrivateKeyDer<'static>,
    ) -> Result<BufReader<Flux>, String> {
        connecter_avec_nom(adresse, certificat_pc, certificat, cle, "accio-pc".into())
    }

    pub fn connecter_avec_nom(
        adresse: SocketAddr,
        certificat_pc: CertificateDer<'static>,
        certificat: CertificateDer<'static>,
        cle: PrivateKeyDer<'static>,
        nom: String,
    ) -> Result<BufReader<Flux>, String> {
        let fournisseur = accio_pc_securite::tls::fournisseur_partage();
        let epingle = Arc::new(crate::moteur::CertificatEpingle {
            attendu: certificat_pc,
            algorithmes: fournisseur.signature_verification_algorithms,
        });
        connecter_avec(adresse, epingle, certificat, cle, nom)
    }

    /// Code manuel : le certificat du PC est encore inconnu. Il est accepté tel quel, la
    /// signature de la poignée de main restant vérifiée ; seule la preuve du code par le PC
    /// l'authentifie ([`code`]).
    pub fn connecter_sans_epinglage(
        adresse: SocketAddr,
        certificat: CertificateDer<'static>,
        cle: PrivateKeyDer<'static>,
    ) -> Result<BufReader<Flux>, String> {
        let fournisseur = accio_pc_securite::tls::fournisseur_partage();
        let inconnu = Arc::new(PcInconnu(fournisseur.signature_verification_algorithms));
        connecter_avec(adresse, inconnu, certificat, cle, "accio-pc".into())
    }

    #[derive(Debug)]
    struct PcInconnu(rustls::crypto::WebPkiSupportedAlgorithms);

    impl ServerCertVerifier for PcInconnu {
        fn verify_server_cert(
            &self,
            _certificat: &CertificateDer<'_>,
            _intermediaires: &[CertificateDer<'_>],
            _nom: &ServerName<'_>,
            _ocsp: &[u8],
            _maintenant: UnixTime,
        ) -> Result<ServerCertVerified, rustls::Error> {
            Ok(ServerCertVerified::assertion())
        }

        fn verify_tls12_signature(
            &self,
            message: &[u8],
            certificat: &CertificateDer<'_>,
            signature: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, rustls::Error> {
            rustls::crypto::verify_tls12_signature(message, certificat, signature, &self.0)
        }

        fn verify_tls13_signature(
            &self,
            message: &[u8],
            certificat: &CertificateDer<'_>,
            signature: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, rustls::Error> {
            rustls::crypto::verify_tls13_signature(message, certificat, signature, &self.0)
        }

        fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
            self.0.supported_schemes()
        }
    }

    fn connecter_avec(
        adresse: SocketAddr,
        verificateur: Arc<dyn ServerCertVerifier>,
        certificat: CertificateDer<'static>,
        cle: PrivateKeyDer<'static>,
        nom: String,
    ) -> Result<BufReader<Flux>, String> {
        let fournisseur = accio_pc_securite::tls::fournisseur_partage();
        let config = ClientConfig::builder_with_provider(fournisseur)
            .with_protocol_versions(accio_pc_securite::tls::VERSIONS)
            .map_err(|e| format!("TLS : {e}"))?
            .dangerous()
            .with_custom_certificate_verifier(verificateur)
            .with_client_auth_cert(vec![certificat], cle)
            .map_err(|e| format!("identité de l'appareil : {e}"))?;
        let nom = ServerName::try_from(nom).map_err(|e| e.to_string())?;
        let conn = ClientConnection::new(Arc::new(config), nom).map_err(|e| e.to_string())?;
        let sock = TcpStream::connect_timeout(&adresse, Duration::from_secs(5))
            .map_err(|e| format!("connexion : {e}"))?;
        sock.set_read_timeout(Some(Duration::from_secs(15)))
            .map_err(|e| e.to_string())?;
        let mut flux = StreamOwned::new(conn, sock);
        // Poignée de main tout de suite : un refus se voit ici
        while flux.conn.is_handshaking() {
            flux.conn
                .complete_io(&mut flux.sock)
                .map_err(|e| format!("poignée de main : {e}"))?;
        }
        Ok(BufReader::new(flux))
    }

    pub fn envoyer(flux: &mut BufReader<Flux>, octets: &[u8]) -> Result<(), String> {
        flux.get_mut()
            .write_all(octets)
            .and_then(|()| flux.get_mut().flush())
            .map_err(|e| format!("envoi : {e}"))
    }

    pub fn ligne(flux: &mut BufReader<Flux>) -> Result<String, String> {
        super::lire_ligne(flux, super::MESSAGE_MAX)?.ok_or_else(|| "connexion fermée".into())
    }

    /// Préambule de la preuve hybride, comme l'appli : la preuve ML-DSA-87 de l'appareil, puis
    /// la réponse du PC, ce qu'il retient de cette clé et sa propre preuve, vérifiée ici pour
    /// cette connexion. L'appelant compare l'empreinte de la preuve du PC à celle qu'il épingle.
    pub fn prouver(
        flux: &mut BufReader<Flux>,
        signataire: &accio_pc_securite::preuve::Signataire,
    ) -> Result<(u8, Option<accio_pc_securite::preuve::Preuve>), String> {
        use accio_pc_securite::preuve::{self, Preuve, Role};
        let ex = flux
            .get_ref()
            .conn
            .export_keying_material([0u8; preuve::EXPORTATEUR], preuve::ETIQUETTE, None)
            .map_err(|e| format!("exportateur TLS : {e}"))?;
        let corps = signataire.prouver(Role::Appareil, &ex)?.encoder();
        let mut message = format!("{}{}\n", super::ENTETE_PREUVE, corps.len()).into_bytes();
        message.extend(corps);
        envoyer(flux, &message)?;
        let entete = ligne(flux)?;
        let n = entete
            .strip_prefix(super::ENTETE_PREUVE)
            .and_then(|n| n.parse::<usize>().ok())
            .filter(|n| (1..=1 + Preuve::MAX).contains(n))
            .ok_or_else(|| format!("réponse inattendue : {entete}"))?;
        let mut reponse = vec![0u8; n];
        flux.read_exact(&mut reponse)
            .map_err(|e| format!("lecture : {e}"))?;
        let pc = match reponse.get(1..) {
            Some(p) if !p.is_empty() => {
                let p = Preuve::decoder(p)?;
                preuve::verifier_signature(&p, Role::Pc, &ex)?;
                Some(p)
            }
            _ => None,
        };
        Ok((reponse[0], pc))
    }

    /// Association v3, comme l'appli : préambule hybride, preuve de l'appareil sur cette
    /// connexion, puis la preuve du PC, vérifiée. `Err` : refus du PC ou preuve du PC fausse.
    pub fn associer(
        flux: &mut BufReader<Flux>,
        signataire: &accio_pc_securite::preuve::Signataire,
        cle: &accio_pc_securite::association::Cle,
    ) -> Result<(), String> {
        let ex = exportateur_association(flux)?;
        prouver(flux, signataire)?;
        let preuve = cle.preuve(accio_pc_securite::preuve::Role::Appareil, &ex);
        let hex: String = preuve.iter().map(|b| format!("{b:02x}")).collect();
        envoyer(
            flux,
            format!("{}{hex}\n", super::ENTETE_ASSOCIATION).as_bytes(),
        )?;
        let reponse = ligne(flux)?;
        let recue = reponse
            .strip_prefix(super::ENTETE_ASSOCIATION)
            .and_then(super::hex_preuve)
            .ok_or_else(|| format!("association refusée : {reponse}"))?;
        if !cle.verifier(accio_pc_securite::preuve::Role::Pc, &ex, &recue) {
            return Err("preuve d'association du PC fausse".into());
        }
        Ok(())
    }

    /// Code manuel, comme l'appli : préambule hybride, sel du PC, preuve de l'appareil, puis la
    /// preuve du PC, vérifiée, et ce que porte le QR code. `Ok(Err(…))` : refus du PC.
    pub fn code(
        flux: &mut BufReader<Flux>,
        signataire: &accio_pc_securite::preuve::Signataire,
        code: &str,
    ) -> Result<Result<serde_json::Value, crate::code_manuel::Refus>, String> {
        use crate::code_manuel as cm;
        use accio_pc_securite::preuve::Role;
        let ex = flux
            .get_ref()
            .conn
            .export_keying_material(
                [0u8; accio_pc_securite::association::EXPORTATEUR],
                cm::ETIQUETTE,
                None,
            )
            .map_err(|e| format!("exportateur TLS : {e}"))?;
        prouver(flux, signataire)?;
        envoyer(flux, format!("{}\n", cm::ENTETE).as_bytes())?;
        let reponse = |flux: &mut BufReader<Flux>| -> Result<String, String> {
            let l = ligne(flux)?;
            l.strip_prefix(cm::ENTETE)
                .and_then(|r| r.strip_prefix(' '))
                .map(str::to_owned)
                .ok_or_else(|| format!("réponse inattendue : {l}"))
        };
        let sel = reponse(flux)?;
        if let Some(refus) = cm::refus(&sel) {
            return Ok(Err(refus));
        }
        let sel = (0..sel.len())
            .step_by(2)
            .map(|i| {
                sel.get(i..i + 2)
                    .and_then(|o| u8::from_str_radix(o, 16).ok())
            })
            .collect::<Option<Vec<u8>>>()
            .ok_or("sel illisible")?;
        let cle = cm::cle_appli(code, &sel)?;
        let preuve = super::hex(&cle.preuve(Role::Appareil, &ex));
        envoyer(flux, format!("{} {preuve}\n", cm::ENTETE).as_bytes())?;
        let fin = reponse(flux)?;
        if let Some(refus) = cm::refus(&fin) {
            return Ok(Err(refus));
        }
        let preuve_pc = super::hex_preuve(&fin).ok_or("preuve du PC illisible")?;
        if !cle.verifier(Role::Pc, &ex, &preuve_pc) {
            return Err("preuve du code par le PC fausse".into());
        }
        let contenu = ligne(flux)?;
        serde_json::from_str(&contenu)
            .map(Ok)
            .map_err(|_| "contenu illisible".into())
    }

    /// Valeur exportée de la connexion, que lie la preuve d'association
    pub fn exportateur_association(
        flux: &BufReader<Flux>,
    ) -> Result<[u8; accio_pc_securite::association::EXPORTATEUR], String> {
        use accio_pc_securite::association as a;
        flux.get_ref()
            .conn
            .export_keying_material([0u8; a::EXPORTATEUR], a::ETIQUETTE, None)
            .map_err(|e| format!("exportateur TLS : {e}"))
    }

    /// Exportateur des actes de la clé de propriétaire sur cette connexion
    pub fn exportateur_proprietaire(flux: &BufReader<Flux>) -> Result<[u8; 32], String> {
        use accio_pc_securite::proprietaire as p;
        flux.get_ref()
            .conn
            .export_keying_material([0u8; p::EXPORTATEUR], p::ETIQUETTE, None)
            .map_err(|e| format!("exportateur TLS : {e}"))
    }

    /// Demande de clé de propriétaire, comme l'appli : préambule hybride, `ACCIOPROP1 <demande>`
    /// et son corps, puis la ligne de réponse (sans l'entête). Le corps éventuel de la réponse
    /// se lit ensuite ([`octets`], [`ligne`]).
    pub fn proprietaire(
        flux: &mut BufReader<Flux>,
        signataire: &accio_pc_securite::preuve::Signataire,
        demande: &str,
        corps: &[u8],
    ) -> Result<String, String> {
        prouver(flux, signataire)?;
        let mut octets = format!("ACCIOPROP1 {demande}\n").into_bytes();
        octets.extend_from_slice(corps);
        envoyer(flux, &octets)?;
        let reponse = ligne(flux)?;
        reponse
            .strip_prefix("ACCIOPROP1 ")
            .map(str::to_owned)
            .ok_or_else(|| format!("réponse inattendue : {reponse}"))
    }

    pub fn octets(flux: &mut BufReader<Flux>, n: usize) -> Result<Vec<u8>, String> {
        let mut o = vec![0; n];
        flux.read_exact(&mut o).map_err(|e| e.to_string())?;
        Ok(o)
    }

    /// `MBCOPY1` : texte du presse-papiers du PC
    pub fn copier(flux: &mut BufReader<Flux>) -> Result<String, String> {
        envoyer(flux, b"MBCOPY1\n")?;
        let entete = ligne(flux)?;
        let n = entete
            .strip_prefix("MBTEXT ")
            .and_then(|n| n.parse::<usize>().ok())
            .ok_or_else(|| format!("réponse inattendue : {entete}"))?;
        let mut octets = vec![0u8; n];
        flux.read_exact(&mut octets)
            .map_err(|e| format!("lecture : {e}"))?;
        String::from_utf8(octets).map_err(|_| "texte illisible".into())
    }

    /// `MBCLIP1` : texte mis dans le presse-papiers du PC ; réponse du PC
    pub fn coller(flux: &mut BufReader<Flux>, texte: &str) -> Result<String, String> {
        let mut demande = format!("MBCLIP1 {}\n", texte.len()).into_bytes();
        demande.extend_from_slice(texte.as_bytes());
        envoyer(flux, &demande)?;
        ligne(flux)
    }

    /// Lit des lignes JSON jusqu'à ce que `garder` en accepte une
    pub fn attendre_message(
        flux: &mut BufReader<Flux>,
        garder: impl Fn(&serde_json::Value) -> bool,
    ) -> Result<serde_json::Value, String> {
        loop {
            let l = ligne(flux)?;
            let v: serde_json::Value =
                serde_json::from_str(&l).map_err(|_| format!("message illisible : {l}"))?;
            if garder(&v) {
                return Ok(v);
            }
        }
    }
}

/// Client et serveur d'essai du canal (développement) :
///
/// - `accio-pc essai-collage serveur <dossier de config du moteur> <port> [<secondes>]` : le canal
///   seul (300 s par défaut), sans
///   service ni droits d'administrateur (moteur d'essai d'`outils/moteur-essai.ps1`), avec le
///   presse-papiers de la session ; affiche son journal et un code manuel ;
/// - `accio-pc essai-collage <ip:port> <certificat du PC> <certificat> <clé> <commande>`, fichiers
///   PEM, commande `copier`, `coller <texte>`, `seq`, `diag <fichier JSON>` ou
///   `sync <secondes> [<mode>]` (messages versionnés, choix du mode de l'écran).
pub fn essai(args: &[String]) -> Result<(), String> {
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};

    let arg = |i: usize| args.get(i).map(String::as_str);
    #[cfg(windows)]
    if arg(0) == Some("serveur") {
        let (Some(dossier), Some(port)) = (arg(1), arg(2).and_then(|p| p.parse::<u16>().ok()))
        else {
            return Err("dossier de config du moteur et port attendus".into());
        };
        let duree = arg(3).and_then(|s| s.parse().ok()).unwrap_or(300);
        return essai::serveur(
            std::path::Path::new(dossier),
            port,
            Duration::from_secs(duree),
        );
    }
    let adresse: SocketAddr = args
        .first()
        .and_then(|a| a.parse().ok())
        .ok_or("adresse attendue (ip:port)")?;
    let (Some(pc), Some(certificat), Some(cle), Some(commande)) = (arg(1), arg(2), arg(3), arg(4))
    else {
        return Err("certificat du PC, certificat, clé et commande attendus".into());
    };
    let pc = CertificateDer::from_pem_file(pc).map_err(|e| format!("{pc} : {e}"))?;
    let certificat =
        CertificateDer::from_pem_file(certificat).map_err(|e| format!("{certificat} : {e}"))?;
    let cle = PrivateKeyDer::from_pem_file(cle).map_err(|e| format!("{cle} : {e}"))?;
    let mut f = client::connecter(adresse, pc, certificat, cle)?;
    match (commande, arg(5)) {
        ("copier", _) => {
            let texte = client::copier(&mut f)?;
            println!("{} caractères :\n{texte}", texte.chars().count());
        }
        ("coller", Some(texte)) => println!("{}", client::coller(&mut f, texte)?),
        ("seq", _) => {
            client::envoyer(&mut f, b"MBSEQ1\n")?;
            println!("{}", client::ligne(&mut f)?);
        }
        ("diag", Some(fichier)) => {
            let rapport = std::fs::read(fichier).map_err(|e| format!("{fichier} : {e}"))?;
            let mut demande = format!("MBDIAG1 {}\n", rapport.len()).into_bytes();
            demande.extend_from_slice(&rapport);
            client::envoyer(&mut f, &demande)?;
            println!("{}", client::ligne(&mut f)?);
        }
        ("versions", _) => {
            let bonjour = json!({"type": "bonjour", "protocole": 7, "protocole_min": 1,
                "capacites": ["etat", "future"], "appli": "essai"});
            client::envoyer(&mut f, format!("ACCIO1\n{bonjour}\n").as_bytes())?;
            let reponse = client::attendre_message(&mut f, |_| true)?;
            if reponse["protocole"] != 1 || reponse["capacites"] != json!(["etat"]) {
                return Err("ACCIO1 : accord de versions ou capacités incorrect.".into());
            }
            for (demande, code) in [
                (
                    json!({"type": "ecran.choix", "id": 1, "mode": "telquel", "version": 1}),
                    "capacite_absente",
                ),
                (json!({"type": "future", "id": 2}), "inconnu"),
            ] {
                client::envoyer(&mut f, format!("{demande}\n").as_bytes())?;
                let reponse = client::attendre_message(&mut f, |m| m["id"] == demande["id"])?;
                if reponse["erreur"] != code {
                    return Err("ACCIO1 : refus attendu absent.".into());
                }
            }
            client::envoyer(&mut f, b"{\"type\":\"ping\",\"id\":3}\n")?;
            client::attendre_message(&mut f, |m| m["type"] == "pong" && m["id"] == 3)?;
            println!(
                "ACCIO1 : version commune, capacité absente, message inconnu et ping vérifiés."
            );
        }
        ("sync", secondes) => {
            let duree = Duration::from_secs(secondes.and_then(|s| s.parse().ok()).unwrap_or(10));
            let bonjour = json!({"type": "bonjour", "protocole": PROTOCOLE, "appli": "essai"});
            client::envoyer(&mut f, format!("ACCIO1\n{bonjour}\n").as_bytes())?;
            if let Some(mode) = arg(6) {
                let version = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis());
                let choix =
                    json!({"type": "ecran.choix", "id": 0, "mode": mode, "version": version});
                client::envoyer(&mut f, format!("{choix}\n").as_bytes())?;
            }
            let fin = Instant::now() + duree;
            let mut id = 1u64;
            while Instant::now() < fin {
                client::envoyer(
                    &mut f,
                    format!("{}\n", json!({"type": "ping", "id": id})).as_bytes(),
                )?;
                client::attendre_message(&mut f, |m| {
                    println!("{m}");
                    m["type"] == "pong" && m["id"] == id
                })?;
                id += 1;
                std::thread::sleep(Duration::from_secs(2));
            }
        }
        _ => return Err("commande inconnue".into()),
    }
    Ok(())
}

/// Serveur d'essai : le canal avec le moteur d'essai, sans service
#[cfg(windows)]
mod essai {
    use super::*;
    use std::path::{Path, PathBuf};

    struct HoteEssai {
        dossier: PathBuf,
        presse_papiers: crate::presse_papiers::Agent,
        choix: Mutex<HashMap<String, Mode>>,
    }

    impl Hote for HoteEssai {
        fn identite(&self) -> Result<Arc<Identite>, String> {
            crate::identite::charger(&self.dossier).map(Arc::new)
        }
        fn appareil(&self, certificat: &[u8]) -> Result<Option<String>, String> {
            crate::identite::appareil(
                &self.dossier.join(crate::config_moteur::FICHIER_ETAT),
                certificat,
            )
        }
        fn presse_papiers(&self) -> &dyn PressePapiers {
            &self.presse_papiers
        }
        fn pc(&self) -> Value {
            json!({"nom": "essai", "moteur": "pret"})
        }
        fn ecran(&self) -> Option<EtatEcran> {
            Some(EtatEcran {
                pilote: true,
                ecrans_pc: 1,
                largeur: 2560,
                hauteur: 1440,
                releve: crate::ecran_session::maintenant(),
                ..Default::default()
            })
        }
        fn choix(&self, appareil: &str) -> Option<Mode> {
            self.choix.lock().ok()?.get(appareil).copied()
        }
        fn garder_choix(&self, appareil: &str, mode: Mode) -> Result<(), String> {
            self.choix
                .lock()
                .map_err(|_| "verrou")?
                .insert(appareil.to_owned(), mode);
            Ok(())
        }
        fn actualiser_ecran(&self) {}
        /// Aucune association sur le serveur d'essai : ni QR code ni code manuel
        fn code_manuel(&self) -> Option<Arc<CodeManuel>> {
            None
        }
        fn code_annule(&self, _code: &Arc<CodeManuel>) {}
        fn rapport(&self, appareil: &str, rapport: &[u8]) -> Result<(), String> {
            self.journal(&format!(
                "Rapport de {appareil} : {} octets, JSON {}",
                rapport.len(),
                if serde_json::from_slice::<Value>(rapport).is_ok() {
                    "lisible"
                } else {
                    "illisible"
                }
            ));
            Ok(())
        }
        fn journal(&self, ligne: &str) {
            println!("{} {ligne}", crate::ecran_session::maintenant());
        }
    }

    pub fn serveur(dossier: &Path, port: u16, duree: Duration) -> Result<(), String> {
        let hote = Arc::new(HoteEssai {
            dossier: dossier.to_path_buf(),
            presse_papiers: crate::presse_papiers::Agent::local(),
            choix: Mutex::new(HashMap::new()),
        });
        // Identité lisible tout de suite, sinon rien ne sert
        hote.identite()?;
        let serveur = Serveur::demarrer(
            hote,
            Arc::new(Evenements::default()),
            SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
        )?;
        println!("À l'écoute sur {}", serveur.adresse());
        std::thread::sleep(duree);
        serveur.arreter();
        Ok(())
    }
}

// --- Service Windows ---

/// Ce que le service donne au canal : le cœur, le presse-papiers de la session, l'identité et
/// l'état du moteur
#[cfg(windows)]
pub struct HoteService {
    coeur: Arc<crate::coeur::Coeur>,
    presse_papiers: crate::presse_papiers::Agent,
    /// Dossier de config du moteur (certificat, clé, état)
    dossier: std::path::PathBuf,
    /// Sélection explicite : aucune déduction depuis les fichiers présents sur le disque.
    natif: Option<Arc<crate::moteur::natif::Natif>>,
    port_natif: u16,
    /// Épinglage Accio conservé pendant la migration ; autorisations fournies par le moteur natif.
    identite_historique: Option<[u8; 32]>,
    /// Identité native déjà vérifiée avant de conserver l'identité historique.
    identite_native: Option<Arc<Identite>>,
    /// Identité lue, avec la taille et la date de ses fichiers
    identite: Mutex<Option<(Vec<Signature>, Arc<Identite>)>>,
    ecran: Mutex<Option<(Option<std::time::SystemTime>, EtatEcran)>>,
}

#[cfg(windows)]
impl HoteService {
    pub fn nouveau(
        coeur: Arc<crate::coeur::Coeur>,
        presse_papiers: crate::presse_papiers::Agent,
        dossier: std::path::PathBuf,
    ) -> Self {
        Self {
            coeur,
            presse_papiers,
            dossier,
            natif: None,
            port_natif: 0,
            identite_historique: None,
            identite_native: None,
            identite: Mutex::new(None),
            ecran: Mutex::new(None),
        }
    }

    /// Le service fournit l’identité native déjà épinglée et son dossier protégé.
    /// Un profil existant doit conserver son identité tant que sa migration n’est pas approuvée.
    pub fn nouveau_natif(
        coeur: Arc<crate::coeur::Coeur>,
        presse_papiers: crate::presse_papiers::Agent,
        dossier: std::path::PathBuf,
        moteur: Arc<crate::moteur::natif::Natif>,
        port_diffusion: u16,
    ) -> Result<Self, String> {
        if port_diffusion == 0 {
            return Err("port de diffusion natif invalide".into());
        }
        let mut hote = Self::nouveau(coeur, presse_papiers, dossier);
        hote.natif = Some(moteur);
        hote.port_natif = port_diffusion;
        Ok(hote)
    }

    /// Conserve le certificat déjà connu des téléphones. Le nouveau moteur est annoncé
    /// sur ce canal authentifié ; aucun certificat reçu du réseau ne remplace cet épinglage.
    pub fn conserver_identite_historique(
        mut self,
        dossier: std::path::PathBuf,
        empreinte: [u8; 32],
    ) -> Result<Self, String> {
        if self.natif.is_none() {
            return Err("migration d’identité sans moteur natif".into());
        }
        if self.identite_historique.is_some() {
            return Err("identité historique déjà conservée".into());
        }
        self.identite_native = Some(self.identite()?);
        self.dossier = dossier;
        self.identite_historique = Some(empreinte);
        self.identite = Mutex::new(None);
        self.identite()?;
        Ok(self)
    }
}

/// Taille et date d'un fichier : changées, il est relu
#[cfg(windows)]
type Signature = (u64, Option<std::time::SystemTime>);

#[cfg(windows)]
fn signature(chemin: &std::path::Path) -> Signature {
    std::fs::metadata(chemin).map_or((0, None), |m| (m.len(), m.modified().ok()))
}

#[cfg(windows)]
impl Hote for HoteService {
    fn identite_native(&self) -> Option<Arc<Identite>> {
        self.identite_native.clone()
    }
    fn fermer_bureau(&self) -> Result<bool, String> {
        let Some(moteur) = &self.natif else {
            return Ok(false);
        };
        moteur.fermer_bureau()?;
        crate::service::terminer_session_native()?;
        Ok(true)
    }
    fn offre(&self) -> Offre {
        self.coeur.offre()
    }

    fn identite(&self) -> Result<Arc<Identite>, String> {
        use crate::config_moteur::{CERTIFICAT, CLE};
        let native = self
            .natif
            .as_ref()
            .filter(|_| self.identite_historique.is_none());
        let cle = if native.is_some() {
            vec![signature(
                &self.dossier.join(crate::identite::FICHIER_NATIF),
            )]
        } else {
            vec![
                signature(&self.dossier.join(CERTIFICAT)),
                signature(&self.dossier.join(CLE)),
            ]
        };
        let mut place = self.identite.lock().map_err(|_| "verrou de l'identité")?;
        if let Some((c, i)) = place.as_ref()
            && *c == cle
        {
            return Ok(Arc::clone(i));
        }
        let i = Arc::new(if let Some(moteur) = native {
            let fichier = std::fs::File::open(self.dossier.join(crate::identite::FICHIER_NATIF))
                .map_err(|e| format!("identité native illisible : {e}"))?;
            let mut chiffre = Vec::new();
            fichier
                .take(128 * 1024 + 1)
                .read_to_end(&mut chiffre)
                .map_err(|e| format!("identité native illisible : {e}"))?;
            let identite = crate::identite::dechiffrer_natif(&chiffre)?;
            let empreinte =
                aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, &identite.certificat);
            if empreinte.as_ref() != moteur.empreinte() {
                return Err("identité native différente du moteur épinglé".into());
            }
            identite
        } else {
            let identite = crate::identite::charger(&self.dossier)?;
            if let Some(attendue) = self.identite_historique {
                let empreinte =
                    aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, &identite.certificat);
                if empreinte.as_ref() != attendue {
                    return Err("identité historique différente de l’épinglage conservé".into());
                }
            }
            identite
        });
        *place = Some((cle, Arc::clone(&i)));
        Ok(i)
    }

    fn appareil(&self, certificat: &[u8]) -> Result<Option<String>, String> {
        if let Some(moteur) = &self.natif {
            return moteur.appareil(certificat);
        }
        crate::identite::appareil(
            &self.dossier.join(crate::config_moteur::FICHIER_ETAT),
            certificat,
        )
    }

    fn appareil_pq(&self, certificat: &[u8]) -> Result<Option<(String, IdentitePq)>, String> {
        if let Some(moteur) = &self.natif {
            return moteur.appareil_canal(certificat);
        }
        Ok(self.appareil(certificat)?.map(|n| (n, IdentitePq::Aucune)))
    }

    fn presse_papiers(&self) -> &dyn PressePapiers {
        &self.presse_papiers
    }

    fn session_presse_papiers(&self) -> Result<u32, String> {
        crate::autonome::console_deverrouillee()?
            .ok_or_else(|| "Session verrouillée ou modifiée pendant le collage.".into())
    }

    fn pc(&self) -> Value {
        let mut pc = self.coeur.vue_pc();
        if let Some(moteur) = &self.natif {
            // L’identité du nouveau transport vient du contrôle local épinglé, jamais d’une découverte.
            let empreinte: String = moteur
                .empreinte()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            pc["diffusion"] = json!({"moteur":"natif", "protocole":1,
                "port":self.port_natif, "empreinte":empreinte});
        }
        pc
    }

    fn image(&self) -> Result<Image, &'static str> {
        self.coeur.image()
    }

    fn ecran(&self) -> Option<EtatEcran> {
        if self.coeur.autonome() {
            return None;
        }
        let dossier = crate::ecran_session::dossier().ok()?;
        let fichier = crate::ecran_session::chemin_etat_ecran(&dossier);
        let date = std::fs::metadata(&fichier).and_then(|m| m.modified()).ok();
        let mut place = self.ecran.lock().ok()?;
        if let Some((d, e)) = place.as_ref()
            && *d == date
        {
            return Some(e.clone());
        }
        let e = crate::ecran_session::lire_etat_ecran(&dossier);
        *place = Some((date, e.clone()));
        Some(e)
    }

    fn choix(&self, appareil: &str) -> Option<Mode> {
        if self.coeur.autonome() {
            return Some(Mode::Telquel);
        }
        let dossier = crate::ecran_session::dossier().ok()?;
        crate::ecran_session::lire_choix(&dossier)
            .get(appareil)
            .copied()
    }

    fn garder_choix(&self, appareil: &str, mode: Mode) -> Result<(), String> {
        if self.coeur.autonome() {
            return Err("Le mode autonome conserve l’écran physique.".into());
        }
        let dossier = crate::ecran_session::dossier()?;
        crate::ecran_session::choisir(&dossier, appareil, mode).map(|_| ())
    }

    fn actualiser_ecran(&self) {
        self.coeur.actualiser_ecran();
    }

    fn association(&self) -> Option<Arc<EnCours>> {
        self.natif.as_ref()?;
        self.coeur.association_en_cours()
    }

    fn approuver_association(
        &self,
        en_cours: &Arc<EnCours>,
        certificat: &[u8],
    ) -> Result<Option<String>, String> {
        self.coeur
            .approuver_association(en_cours, &preuve::empreinte(certificat))
    }

    fn reprendre_association(&self, en_cours: &Arc<EnCours>, appareil: &str) -> Result<(), String> {
        self.coeur.reprendre_association(en_cours, appareil)
    }

    fn proprietaires(&self) -> Option<&Registre> {
        self.natif.as_ref()?;
        Some(self.coeur.proprietaires())
    }

    fn admettre(&self, nom_demande: &str, certificat: &[u8]) -> Result<Option<String>, String> {
        self.coeur
            .admettre_appareil(nom_demande, &preuve::empreinte(certificat))
    }

    fn retirer(&self, empreinte: &str) -> Result<(), String> {
        self.coeur.retirer_par_empreinte(empreinte)
    }

    fn appareils(&self) -> Vec<(String, String, i64)> {
        self.coeur.liste_appareils()
    }

    fn preuve_association_fausse(&self, en_cours: &Arc<EnCours>) {
        self.coeur.preuve_association_fausse(en_cours);
    }

    fn code_manuel(&self) -> Option<Arc<CodeManuel>> {
        self.coeur.code_manuel()
    }

    fn code_annule(&self, code: &Arc<CodeManuel>) {
        self.coeur.code_annule(code);
    }

    fn rapport(&self, appareil: &str, rapport: &[u8]) -> Result<(), String> {
        self.coeur.rapport_appli(appareil, rapport)
    }

    fn journal(&self, ligne: &str) {
        self.coeur.journal(ligne);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
    use std::io::BufReader;

    /// Ce qui reste à lire est-il vide (connexion fermée par le PC) ?
    fn ferme(flux: &mut BufReader<client::Flux>) -> bool {
        matches!(flux.fill_buf().map(<[u8]>::is_empty), Ok(true) | Err(_))
    }

    struct Certifie {
        certificat: CertificateDer<'static>,
        cle: Vec<u8>,
    }

    impl Certifie {
        fn nouveau(nom: &str) -> Self {
            let c = rcgen::generate_simple_self_signed(vec![nom.into()]).expect("certificat");
            Self {
                certificat: c.cert.der().clone(),
                cle: c.signing_key.serialize_der(),
            }
        }

        fn cle(&self) -> PrivateKeyDer<'static> {
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(self.cle.clone()))
        }
    }

    #[derive(Default)]
    struct FauxPressePapiers {
        texte: Mutex<String>,
        sequence: Mutex<u32>,
    }

    impl PressePapiers for FauxPressePapiers {
        fn sequence(&self) -> Result<u32, String> {
            Ok(*self.sequence.lock().expect("verrou"))
        }
        fn lire(&self) -> Result<String, String> {
            Ok(self.texte.lock().expect("verrou").clone())
        }
        fn ecrire(&self, texte: &str) -> Result<(), String> {
            *self.texte.lock().expect("verrou") = texte.to_owned();
            *self.sequence.lock().expect("verrou") += 1;
            Ok(())
        }
    }

    struct FauxHote {
        pc: Certifie,
        native: Mutex<Option<Arc<Identite>>>,
        appareils: Mutex<Vec<(Vec<u8>, String)>>,
        /// Identité ML-DSA-87 que le faux moteur retient pour chaque appareil
        pq: Mutex<IdentitePq>,
        presse: FauxPressePapiers,
        etat: Mutex<Value>,
        ecran: Mutex<Option<EtatEcran>>,
        image: Mutex<Image>,
        choix: Mutex<HashMap<String, Mode>>,
        code: Mutex<Option<Arc<CodeManuel>>>,
        annule: AtomicBool,
        /// Association v3 en cours, et les certificats dont la demande est arrivée au moteur
        association: Mutex<Option<Arc<EnCours>>>,
        demandes: Mutex<Vec<Vec<u8>>>,
        preuves_fausses: AtomicUsize,
        registre: Registre,
        fermeture: Mutex<Result<bool, String>>,
        rapports: Mutex<Vec<(String, Vec<u8>)>>,
        journal: Mutex<Vec<String>>,
    }

    impl Hote for FauxHote {
        fn identite_native(&self) -> Option<Arc<Identite>> {
            self.native.lock().unwrap().clone()
        }
        fn fermer_bureau(&self) -> Result<bool, String> {
            self.fermeture.lock().unwrap().clone()
        }
        fn identite(&self) -> Result<Arc<Identite>, String> {
            Ok(Arc::new(Identite {
                certificat: self.pc.certificat.clone(),
                cle: self.pc.cle(),
                mldsa: None,
            }))
        }
        fn appareil(&self, certificat: &[u8]) -> Result<Option<String>, String> {
            Ok(self
                .appareils
                .lock()
                .expect("verrou")
                .iter()
                .find(|(c, _)| c == certificat)
                .map(|(_, n)| n.clone()))
        }
        fn appareil_pq(&self, certificat: &[u8]) -> Result<Option<(String, IdentitePq)>, String> {
            let pq = *self.pq.lock().expect("verrou");
            Ok(self.appareil(certificat)?.map(|n| (n, pq)))
        }
        fn presse_papiers(&self) -> &dyn PressePapiers {
            &self.presse
        }
        fn pc(&self) -> Value {
            self.etat.lock().expect("verrou").clone()
        }
        fn image(&self) -> Result<Image, &'static str> {
            Ok(*self.image.lock().expect("verrou"))
        }
        fn ecran(&self) -> Option<EtatEcran> {
            self.ecran.lock().expect("verrou").clone()
        }
        fn choix(&self, appareil: &str) -> Option<Mode> {
            self.choix.lock().expect("verrou").get(appareil).copied()
        }
        fn garder_choix(&self, appareil: &str, mode: Mode) -> Result<(), String> {
            self.choix
                .lock()
                .expect("verrou")
                .insert(appareil.to_owned(), mode);
            Ok(())
        }
        fn actualiser_ecran(&self) {}
        fn association(&self) -> Option<Arc<EnCours>> {
            self.association.lock().expect("verrou").clone()
        }
        fn approuver_association(
            &self,
            en_cours: &Arc<EnCours>,
            certificat: &[u8],
        ) -> Result<Option<String>, String> {
            let mut a = self.association.lock().expect("verrou");
            if !a.as_ref().is_some_and(|x| Arc::ptr_eq(x, en_cours)) {
                return Err("association terminée".into());
            }
            if !self
                .demandes
                .lock()
                .expect("verrou")
                .iter()
                .any(|c| c == certificat)
            {
                return Ok(None);
            }
            *a = None;
            self.appareils
                .lock()
                .expect("verrou")
                .push((certificat.to_vec(), "iPhone 2".into()));
            Ok(Some("iPhone 2".into()))
        }
        fn reprendre_association(
            &self,
            en_cours: &Arc<EnCours>,
            appareil: &str,
        ) -> Result<(), String> {
            let mut a = self.association.lock().expect("verrou");
            if !a.as_ref().is_some_and(|x| Arc::ptr_eq(x, en_cours)) {
                return Err("association terminée".into());
            }
            *a = None;
            self.journal(&format!("Association reprise : {appareil}"));
            Ok(())
        }
        fn preuve_association_fausse(&self, _en_cours: &Arc<EnCours>) {
            self.preuves_fausses.fetch_add(1, Ordering::AcqRel);
        }
        fn proprietaires(&self) -> Option<&Registre> {
            Some(&self.registre)
        }
        fn admettre(&self, nom_demande: &str, certificat: &[u8]) -> Result<Option<String>, String> {
            if nom_demande != proprietaire::nom_demande(&preuve::empreinte(certificat)) {
                return Err("nom de demande inattendu".into());
            }
            if !self
                .demandes
                .lock()
                .expect("verrou")
                .iter()
                .any(|c| c == certificat)
            {
                return Ok(None);
            }
            self.appareils
                .lock()
                .expect("verrou")
                .push((certificat.to_vec(), "iPhone 3".into()));
            Ok(Some("iPhone 3".into()))
        }
        fn retirer(&self, empreinte: &str) -> Result<(), String> {
            self.appareils
                .lock()
                .expect("verrou")
                .retain(|(c, _)| hex(&preuve::empreinte(c)) != empreinte);
            Ok(())
        }
        fn appareils(&self) -> Vec<(String, String, i64)> {
            self.appareils
                .lock()
                .expect("verrou")
                .iter()
                .map(|(c, n)| (hex(&preuve::empreinte(c)), n.clone(), 0))
                .collect()
        }
        fn code_manuel(&self) -> Option<Arc<CodeManuel>> {
            self.code.lock().expect("verrou").clone()
        }
        fn code_annule(&self, _code: &Arc<CodeManuel>) {
            self.annule.store(true, Ordering::Release);
            *self.code.lock().expect("verrou") = None;
        }
        fn rapport(&self, appareil: &str, rapport: &[u8]) -> Result<(), String> {
            self.rapports
                .lock()
                .expect("verrou")
                .push((appareil.to_owned(), rapport.to_vec()));
            Ok(())
        }
        fn journal(&self, ligne: &str) {
            self.journal.lock().expect("verrou").push(ligne.to_owned());
        }
    }

    struct Banc {
        hote: Arc<FauxHote>,
        evenements: Arc<Evenements>,
        serveur: Serveur,
        iphone: Certifie,
    }

    impl Banc {
        fn nouveau() -> Self {
            let iphone = Certifie::nouveau("iphone");
            let hote = Arc::new(FauxHote {
                pc: Certifie::nouveau("accio-pc"),
                native: Mutex::new(None),
                appareils: Mutex::new(vec![(iphone.certificat.to_vec(), "iPhone".into())]),
                pq: Mutex::new(IdentitePq::Aucune),
                presse: FauxPressePapiers::default(),
                etat: Mutex::new(json!({"nom": "PC", "moteur": "pret"})),
                ecran: Mutex::new(None),
                image: Mutex::default(),
                choix: Mutex::new(HashMap::new()),
                code: Mutex::new(None),
                annule: AtomicBool::new(false),
                association: Mutex::new(None),
                demandes: Mutex::new(Vec::new()),
                preuves_fausses: AtomicUsize::new(0),
                registre: Registre::en_memoire(),
                fermeture: Mutex::new(Ok(false)),
                rapports: Mutex::new(Vec::new()),
                journal: Mutex::new(Vec::new()),
            });
            let evenements = Arc::new(Evenements::default());
            // 127.0.0.1 seulement : aucune fenêtre du pare-feu pendant les essais
            let serveur = Serveur::demarrer(
                Arc::clone(&hote) as Arc<dyn Hote>,
                Arc::clone(&evenements),
                SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
            )
            .expect("serveur");
            Self {
                hote,
                evenements,
                serveur,
                iphone,
            }
        }

        fn client(&self, qui: &Certifie) -> Result<BufReader<client::Flux>, String> {
            client::connecter(
                self.serveur.adresse(),
                self.hote.pc.certificat.clone(),
                qui.certificat.clone(),
                qui.cle(),
            )
        }

        /// Le client est-il refusé ? (à la poignée de main ou à la première demande)
        fn refuse(&self, qui: &Certifie) -> bool {
            match self.client(qui) {
                Err(_) => true,
                Ok(mut f) => {
                    let _ = client::envoyer(&mut f, b"MBSEQ1\n");
                    client::ligne(&mut f).is_err()
                }
            }
        }

        fn journal(&self) -> String {
            self.hote.journal.lock().expect("verrou").join("\n")
        }
    }

    #[test]
    fn identites_native_et_historique_gardent_les_memes_autorisations() {
        let b = Banc::nouveau();
        let native = Certifie::nouveau("natif");
        *b.hote.native.lock().unwrap() = Some(Arc::new(Identite {
            certificat: native.certificat.clone(),
            cle: native.cle(),
            mldsa: None,
        }));
        let connecter = |certificat_pc: CertificateDer<'static>, nom: String, qui: &Certifie| {
            let mut flux = client::connecter_avec_nom(
                b.serveur.adresse(),
                certificat_pc,
                qui.certificat.clone(),
                qui.cle(),
                nom,
            )?;
            client::envoyer(&mut flux, b"MBSEQ1\n")?;
            client::ligne(&mut flux)
        };
        assert!(connecter(b.hote.pc.certificat.clone(), "accio-pc".into(), &b.iphone).is_ok());
        let nom = nom_identite(&native.certificat);
        assert!(connecter(native.certificat.clone(), nom.clone(), &b.iphone).is_ok());
        assert!(connecter(native.certificat.clone(), "inconnu".into(), &b.iphone).is_err());
        assert!(connecter(b.hote.pc.certificat.clone(), nom.clone(), &b.iphone).is_err());
        let inconnu = Certifie::nouveau("inconnu");
        assert!(connecter(native.certificat.clone(), nom.clone(), &inconnu).is_err());
        b.hote.appareils.lock().unwrap().clear();
        assert!(connecter(native.certificat.clone(), nom, &b.iphone).is_err());
        assert!(connecter(b.hote.pc.certificat.clone(), "accio-pc".into(), &b.iphone).is_err());
    }

    #[test]
    fn fermeture_native_authentifiee_et_retour_historique_explicite() {
        let b = Banc::nouveau();
        for (resultat, attendu) in [
            (Ok(false), "HISTORIQUE"),
            (Ok(true), "OK"),
            (Err("restauration refusée".into()), "ERREUR"),
        ] {
            *b.hote.fermeture.lock().unwrap() = resultat;
            let mut f = b.client(&b.iphone).unwrap();
            client::envoyer(&mut f, b"MBQUIT1\n").unwrap();
            assert_eq!(client::ligne(&mut f).unwrap(), attendu);
        }
        b.hote.appareils.lock().unwrap().clear();
        assert!(b.refuse(&b.iphone));
    }

    #[test]
    fn collage_interrompu_par_verrouillage() {
        let b = Banc::nouveau();
        let mut f = b.client(&b.iphone).expect("connexion");
        client::envoyer(&mut f, b"MBCLIP1 2\na").expect("début du message");
        let mut autre = b.client(&b.iphone).expect("seconde connexion");
        client::envoyer(&mut autre, b"MBSEQ1\n").expect("envoi");
        assert_eq!(client::ligne(&mut autre).expect("réponse"), "MBSEQ 0");
        b.evenements.signaler("verrouillage");
        client::envoyer(&mut f, b"b").expect("fin du message");
        assert!(client::ligne(&mut f).is_err());
        assert!(
            b.hote
                .presse
                .texte
                .lock()
                .expect("presse-papiers")
                .is_empty()
        );
    }

    proptest::proptest! {
        #[test]
        fn entetes_et_corps_bornes(donnees in proptest::collection::vec(proptest::prelude::any::<u8>(), 0..192),
            taille in 0usize..160, version in 2u8..=255, supplement in 1usize..1000) {
            use proptest::prelude::*;
            let lire = |octets: &[u8]| lire_ligne(&mut &octets[..], ENTETE_MAX)
                .and_then(|ligne| decoder_entete(&ligne.ok_or("fin")?).map(|(n,t)| (n.to_owned(),t)));
            if let Ok((nom, n)) = lire(&donnees) {
                prop_assert!(["ACCIO1","MBCLIP1","MBCOPY1","MBSEQ1","MBQUIT1","MBDIAG1"].contains(&nom.as_str()));
                prop_assert!(n.is_none_or(|t| t <= TEXTE_MAX));
            }
            for (prefixe, corps) in [("ACCIO",false), ("MBCLIP",true), ("MBCOPY",false), ("MBSEQ",false), ("MBQUIT",false), ("MBDIAG",true)] {
                let nom = format!("{prefixe}1");
                let argument = if corps { format!(" {taille}") } else { String::new() };
                let valide = format!("{nom}{argument}\n");
                prop_assert_eq!(lire(valide.as_bytes()), Ok((nom.clone(),corps.then_some(taille))));
                prop_assert!(lire(valide.trim_end().as_bytes()).is_err());
                let autre = format!("{prefixe}{version}{argument}\n");
                prop_assert!(lire(autre.as_bytes()).is_err());
                let enorme = format!("{nom} {}\n", TEXTE_MAX + supplement);
                prop_assert!(lire(enorme.as_bytes()).is_err());
                if corps {
                    let lu=lire_corps(&mut donnees.as_slice(), taille);
                    prop_assert_eq!(lu.is_ok(), donnees.len() >= taille);
                    if let Ok(v)=lu { prop_assert_eq!(v.as_slice(), &donnees[..taille]); }
                }
            }
        }

        #[test]
        fn accio1_objets_et_lignes(donnees in proptest::collection::vec(proptest::prelude::any::<u8>(), 0..256), id in proptest::prelude::any::<u32>(), surplus in 1usize..64) {
            use proptest::prelude::*;
            let accord = Offre::socle().negocier(&Offre::socle()).expect("accord");
            let b = Banc::nouveau();
            if let Ok(texte) = std::str::from_utf8(&donnees) {
                let reponse = traiter(&b.serveur.partage,"essai",texte,&accord);
                prop_assert!(reponse.is_object());
            }
            let ping=json!({"type":"ping","id":id}).to_string();
            prop_assert_eq!(traiter(&b.serveur.partage,"essai",&ping,&accord)["id"].clone(), json!(id));
            prop_assert_eq!(traiter(&b.serveur.partage,"essai",&ping[..ping.len()-1],&accord)["erreur"].clone(), json!("illisible"));
            let version=json!({"type":"bonjour","protocole":2,"protocole_min":2});
            prop_assert!(messages::bonjour(&Offre::socle(), &version,"test","test").is_err());
            let mut long=vec![b'a';MESSAGE_MAX+surplus]; long.push(b'\n');
            prop_assert!(lire_ligne(&mut long.as_slice(),MESSAGE_MAX).is_err());
        }
    }

    #[test]
    fn coupure_en_cours_de_message_conserve_le_presse_papiers() {
        let b = Banc::nouveau();
        let mut f = b.client(&b.iphone).expect("connexion");
        client::envoyer(&mut f, b"MBCLIP1 20\nincomplet").expect("début du message");
        drop(f);
        let mut suivant = b.client(&b.iphone).expect("nouvelle connexion");
        assert_eq!(client::copier(&mut suivant).expect("lecture"), "");
        let mut invalide = b.client(&b.iphone).expect("connexion");
        client::envoyer(&mut invalide, b"MBCLIP1 1\n\xff").expect("envoi");
        assert!(client::ligne(&mut invalide).is_err());
        assert!(
            b.hote
                .presse
                .texte
                .lock()
                .expect("presse-papiers")
                .is_empty()
        );
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "Mesure isolée des ressources Windows sur mille connexions"]
    fn endurance_collage() {
        let b = Banc::nouveau();
        let port = b.serveur.adresse().port();
        let relier = || {
            let mut f = b.client(&b.iphone).expect("connexion TLS mutuelle");
            client::envoyer(&mut f, b"MBSEQ1\n").expect("envoi");
            assert_eq!(client::ligne(&mut f).expect("réponse"), "MBSEQ 0");
            assert!(ferme(&mut f));
        };
        for _ in 0..32 {
            relier();
        }
        let avant = crate::endurance::mesurer("Collage avant", port);
        for n in 1..=1000 {
            relier();
            if n == 500 {
                crate::endurance::mesurer("Collage 500", port);
            }
        }
        let apres = crate::endurance::mesurer("Collage 1000", port);
        assert_eq!(b.serveur.partage.connexions.load(Ordering::Acquire), 0);
        b.serveur.arreter();
        assert!(TcpStream::connect_timeout(&b.serveur.adresse(), Duration::from_secs(1)).is_err());
        crate::endurance::verifier(&avant, &apres);
    }

    #[test]
    fn capacite_du_collage_et_place_liberee() {
        let b = Banc::nouveau();
        let mut clients = Vec::new();
        for _ in 0..CONNEXIONS_MAX {
            clients.push(TcpStream::connect(b.serveur.adresse()).expect("connexion"));
        }
        let fin = Instant::now() + Duration::from_secs(3);
        while b.serveur.partage.connexions.load(Ordering::Acquire) != CONNEXIONS_MAX
            && Instant::now() < fin
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            b.serveur.partage.connexions.load(Ordering::Acquire),
            CONNEXIONS_MAX
        );
        assert!(b.refuse(&b.iphone));
        drop(clients);
        let fin = Instant::now() + Duration::from_secs(3);
        while b.serveur.partage.connexions.load(Ordering::Acquire) != 0 && Instant::now() < fin {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!b.refuse(&b.iphone));
    }

    #[test]
    fn anciens_messages() {
        let b = Banc::nouveau();
        // iPhone → PC : fins de ligne de Windows
        let mut f = b.client(&b.iphone).expect("connexion");
        assert_eq!(
            client::coller(&mut f, "secret\nligne 2").expect("collé"),
            "OK"
        );
        assert_eq!(
            *b.hote.presse.texte.lock().expect("verrou"),
            "secret\r\nligne 2"
        );
        // Une demande par connexion
        assert!(ferme(&mut f));
        // PC → iPhone : fins de ligne de l'iPhone
        let mut f = b.client(&b.iphone).expect("connexion");
        assert_eq!(client::copier(&mut f).expect("copié"), "secret\nligne 2");
        let mut f = b.client(&b.iphone).expect("connexion");
        client::envoyer(&mut f, b"MBSEQ1\n").expect("envoi");
        assert_eq!(client::ligne(&mut f).expect("réponse"), "MBSEQ 1");
        // Presse-papiers vide
        *b.hote.presse.texte.lock().expect("verrou") = String::new();
        let mut f = b.client(&b.iphone).expect("connexion");
        assert_eq!(client::copier(&mut f).expect("copié"), "");
        // Rapport de l'appli
        let mut f = b.client(&b.iphone).expect("connexion");
        let rapport = br#"{"appli":"0.13.0"}"#;
        let mut demande = format!("MBDIAG1 {}\n", rapport.len()).into_bytes();
        demande.extend_from_slice(rapport);
        client::envoyer(&mut f, &demande).expect("envoi");
        assert_eq!(client::ligne(&mut f).expect("réponse"), "OK");
        let fin = Instant::now() + Duration::from_secs(5);
        while b.hote.rapports.lock().expect("verrou").is_empty() && Instant::now() < fin {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(
            b.hote.rapports.lock().expect("verrou")[0],
            ("iPhone".to_owned(), rapport.to_vec())
        );
        // Demande inconnue, taille refusée : connexion fermée sans réponse
        let mut f = b.client(&b.iphone).expect("connexion");
        client::envoyer(&mut f, b"MBRIEN1\n").expect("envoi");
        assert!(client::ligne(&mut f).is_err());
        let mut f = b.client(&b.iphone).expect("connexion");
        client::envoyer(&mut f, format!("MBCLIP1 {}\n", TEXTE_MAX + 1).as_bytes()).expect("envoi");
        assert!(client::ligne(&mut f).is_err());
        // Jamais de texte collé au journal
        let journal = b.journal();
        assert!(journal.contains("texte reçu de iPhone, 15 caractères"));
        assert!(!journal.contains("secret"));
    }

    #[test]
    fn canal_negocie_un_echange_hybride_post_quantique() {
        let b = Banc::nouveau();
        let mut flux = b.client(&b.iphone).expect("connexion authentifiée");
        assert_eq!(
            flux.get_ref()
                .conn
                .negotiated_key_exchange_group()
                .map(|g| g.name()),
            Some(rustls::NamedGroup::X25519MLKEM768)
        );
        assert_eq!(
            flux.get_ref().conn.protocol_version(),
            Some(rustls::ProtocolVersion::TLSv1_3)
        );
        client::envoyer(&mut flux, b"MBSEQ1\n").expect("envoi");
        assert_eq!(client::ligne(&mut flux).expect("réponse"), "MBSEQ 0");
    }

    /// L'appli calcule l'exportateur de la preuve hybride avec OpenSSL : même valeur des deux côtés.
    #[test]
    #[ignore = "OpenSSL 3.5+ explicite et connexion locale"]
    fn exportateur_de_preuve_identique_avec_openssl() {
        use std::process::{Command, Stdio};
        let openssl = std::env::var_os("ACCIO_TEST_OPENSSL").expect("chemin OpenSSL explicite");
        let pc = Certifie::nouveau("accio-pc");
        let config =
            ServerConfig::builder_with_provider(accio_pc_securite::tls::fournisseur_partage())
                .with_protocol_versions(accio_pc_securite::tls::VERSIONS)
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(vec![pc.certificat.clone()], pc.cle())
                .unwrap();
        let ecoute = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let adresse = ecoute.local_addr().unwrap();
        let serveur = std::thread::spawn(move || {
            let (mut sock, _) = ecoute.accept().unwrap();
            let mut conn = ServerConnection::new(Arc::new(config)).unwrap();
            while conn.is_handshaking() {
                conn.complete_io(&mut sock).unwrap();
            }
            let ex = exportateur(&conn).unwrap();
            conn.send_close_notify();
            let _ = conn.complete_io(&mut sock);
            ex
        });
        let sortie = Command::new(openssl)
            .args(["s_client", "-connect", &adresse.to_string(), "-tls1_3"])
            .args(["-groups", "X25519MLKEM768", "-keymatexportlen", "32"])
            .arg("-keymatexport")
            .arg(std::str::from_utf8(preuve::ETIQUETTE).unwrap())
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let ex = serveur.join().unwrap();
        let texte = String::from_utf8_lossy(&sortie.stdout);
        let attendu: String = ex.iter().map(|o| format!("{o:02X}")).collect();
        assert!(texte.contains(&attendu), "{texte}");
    }

    #[test]
    #[ignore = "OpenSSL 3.5+ explicite, identités éphémères et connexion locale"]
    fn canal_hybride_interopere_avec_openssl() {
        use base64::Engine;
        use std::process::{Command, Stdio};
        let openssl = std::env::var_os("ACCIO_TEST_OPENSSL").expect("chemin OpenSSL explicite");
        let b = Banc::nouveau();
        let dossier =
            std::env::temp_dir().join(format!("accio-tls-{:016x}", getrandom::u64().unwrap()));
        std::fs::create_dir(&dossier).unwrap();
        let pem = |nom: &str, genre: &str, der: &[u8]| {
            let texte = base64::engine::general_purpose::STANDARD.encode(der);
            let lignes = texte
                .as_bytes()
                .chunks(64)
                .map(|c| std::str::from_utf8(c).unwrap())
                .collect::<Vec<_>>()
                .join("\n");
            let chemin = dossier.join(nom);
            std::fs::write(
                &chemin,
                format!("-----BEGIN {genre}-----\n{lignes}\n-----END {genre}-----\n"),
            )
            .unwrap();
            chemin
        };
        let pc = pem("pc.pem", "CERTIFICATE", &b.hote.pc.certificat);
        let cert = pem("client.pem", "CERTIFICATE", &b.iphone.certificat);
        let cle = pem("client.key", "PRIVATE KEY", &b.iphone.cle);
        let mut enfant = Command::new(openssl)
            .args([
                "s_client",
                "-connect",
                &b.serveur.adresse().to_string(),
                "-servername",
                "accio-pc",
                "-verify_hostname",
                "accio-pc",
                "-verify_return_error",
                "-tls1_3",
                "-groups",
                "X25519MLKEM768",
                "-brief",
                "-ign_eof",
            ])
            .arg("-CAfile")
            .arg(pc)
            .arg("-cert")
            .arg(cert)
            .arg("-key")
            .arg(cle)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        enfant.stdin.take().unwrap().write_all(b"MBSEQ1\n").unwrap();
        let limite = Instant::now() + Duration::from_secs(10);
        while enfant.try_wait().unwrap().is_none() && Instant::now() < limite {
            std::thread::sleep(Duration::from_millis(20));
        }
        if enfant.try_wait().unwrap().is_none() {
            enfant.kill().unwrap();
        }
        let resultat = enfant.wait_with_output().unwrap();
        for nom in ["pc.pem", "client.pem", "client.key"] {
            std::fs::remove_file(dossier.join(nom)).unwrap();
        }
        std::fs::remove_dir(dossier).unwrap();
        let diagnostic = String::from_utf8_lossy(&resultat.stderr);
        assert!(resultat.status.success(), "{diagnostic}");
        assert!(
            diagnostic.contains("TLSv1.3") && diagnostic.contains("X25519MLKEM768"),
            "{diagnostic}"
        );
        assert_eq!(String::from_utf8_lossy(&resultat.stdout).trim(), "MBSEQ 0");
    }

    fn signataire_mldsa() -> accio_pc_securite::preuve::Signataire {
        let cle = rcgen::KeyPair::generate_for(&rcgen::PKCS_ML_DSA_87).expect("clé");
        let c = rcgen::CertificateParams::new(vec!["accio".into()])
            .expect("paramètres")
            .self_signed(&cle)
            .expect("certificat");
        accio_pc_securite::preuve::Signataire::depuis_pem(&c.pem(), &cle.serialize_pem())
            .expect("identité ML-DSA-87")
    }

    /// Donne au PC du banc une identité ML-DSA-87, à côté de son certificat P-256.
    fn pc_hybride(b: &Banc) -> Arc<accio_pc_securite::preuve::Signataire> {
        let s = Arc::new(signataire_mldsa());
        *b.hote.native.lock().unwrap() = Some(Arc::new(Identite {
            certificat: b.hote.pc.certificat.clone(),
            cle: b.hote.pc.cle(),
            mldsa: Some(Arc::clone(&s)),
        }));
        s
    }

    /// Association v3 : un appareil inconnu n'entre que pour prouver qu'il a vu le QR code, sur
    /// cette connexion ; le PC approuve alors la demande de ce même certificat et prouve à son
    /// tour. Sans association en cours, rien ne change.
    #[test]
    fn association_v3_approuve_seulement_l_appareil_qui_prouve() {
        let b = Banc::nouveau();
        pc_hybride(&b);
        let appli = signataire_mldsa();
        let nouveau = Certifie::nouveau("iphone-2");
        let empreinte_pc = preuve::empreinte(&b.hote.pc.certificat);
        // Sans association : inconnu, refusé.
        assert!(b.refuse(&nouveau));
        let en_cours = Arc::new(EnCours::nouvelle("ABCDEFGHIJKLMNOP", &empreinte_pc).unwrap());
        *b.hote.association.lock().unwrap() = Some(Arc::clone(&en_cours));
        // Pendant l'association, un inconnu n'obtient rien d'autre : ni demande ordinaire,
        // ni demande après la seule preuve hybride.
        let mut f = b.client(&nouveau).unwrap();
        client::envoyer(&mut f, b"MBSEQ1\n").unwrap();
        assert_eq!(client::ligne(&mut f).unwrap(), "ACCIOASSOC3 refus");
        assert!(ferme(&mut f));
        let mut f = b.client(&nouveau).unwrap();
        client::prouver(&mut f, &appli).unwrap();
        client::envoyer(&mut f, b"MBSEQ1\n").unwrap();
        assert_eq!(client::ligne(&mut f).unwrap(), "ACCIOASSOC3 refus");
        assert!(ferme(&mut f));
        // Mauvais secret : refus, compté.
        let autre = EnCours::nouvelle("ABCDEFGHIJKLMNOQ", &empreinte_pc).unwrap();
        let mut f = b.client(&nouveau).unwrap();
        let refus = client::associer(&mut f, &appli, autre.cle()).unwrap_err();
        assert!(refus.contains("refus"), "{refus}");
        assert_eq!(b.hote.preuves_fausses.load(Ordering::Acquire), 1);
        // Preuve juste, mais faite pour une autre connexion (relais) : refus.
        let f1 = b.client(&nouveau).unwrap();
        let ex1 = client::exportateur_association(&f1).unwrap();
        let mut f2 = b.client(&nouveau).unwrap();
        client::prouver(&mut f2, &appli).unwrap();
        let relayee = en_cours.cle().preuve(Role::Appareil, &ex1);
        let hex: String = relayee.iter().map(|o| format!("{o:02x}")).collect();
        client::envoyer(&mut f2, format!("{ENTETE_ASSOCIATION}{hex}\n").as_bytes()).unwrap();
        assert_eq!(client::ligne(&mut f2).unwrap(), "ACCIOASSOC3 refus");
        drop(f1);
        assert_eq!(b.hote.preuves_fausses.load(Ordering::Acquire), 2);
        // Preuve juste sans demande d'appairage de ce certificat au moteur : refus après l'attente.
        let mut f = b.client(&nouveau).unwrap();
        assert!(client::associer(&mut f, &appli, en_cours.cle()).is_err());
        assert!(b.hote.association.lock().unwrap().is_some());
        // Demande arrivée : approuvée, puis preuve du PC vérifiée par l'appareil.
        b.hote
            .demandes
            .lock()
            .unwrap()
            .push(nouveau.certificat.to_vec());
        let mut f = b.client(&nouveau).unwrap();
        client::associer(&mut f, &appli, en_cours.cle()).unwrap();
        assert!(b.hote.association.lock().unwrap().is_none());
        assert_eq!(b.hote.preuves_fausses.load(Ordering::Acquire), 2);
        // Désormais appairé : le canal ordinaire le sert.
        let mut f = b.client(&nouveau).unwrap();
        client::prouver(&mut f, &appli).unwrap();
        client::envoyer(&mut f, b"MBSEQ1\n").unwrap();
        assert!(client::ligne(&mut f).is_ok());
        // Association terminée : un autre inconnu est de nouveau refusé.
        assert!(b.refuse(&Certifie::nouveau("iphone-3")));
        assert!(b.journal().contains("appareil inconnu ou retiré"));
    }

    /// Un appareil déjà appairé dont l'appli a oublié le PC se réassocie : le moteur accorde
    /// déjà sa demande, la preuve suffit. Pendant l'association, ses demandes ordinaires passent
    /// avec le préambule hybride et seulement avec lui.
    #[test]
    fn association_v3_reprend_un_appareil_deja_appaire() {
        let b = Banc::nouveau();
        pc_hybride(&b);
        let appli = signataire_mldsa();
        let empreinte_pc = preuve::empreinte(&b.hote.pc.certificat);
        let en_cours = Arc::new(EnCours::nouvelle("ABCDEFGHIJKLMNOP", &empreinte_pc).unwrap());
        *b.hote.association.lock().unwrap() = Some(Arc::clone(&en_cours));
        // Sans préambule : refus pendant l'association.
        let mut f = b.client(&b.iphone).unwrap();
        client::envoyer(&mut f, b"MBSEQ1\n").unwrap();
        assert_eq!(client::ligne(&mut f).unwrap(), "ACCIOASSOC3 refus");
        // Avec : la demande ordinaire est servie.
        let mut f = b.client(&b.iphone).unwrap();
        client::prouver(&mut f, &appli).unwrap();
        client::envoyer(&mut f, b"MBSEQ1\n").unwrap();
        assert!(client::ligne(&mut f).unwrap().starts_with("MBSEQ "));
        // Mauvais secret : refus, compté.
        let autre = EnCours::nouvelle("ABCDEFGHIJKLMNOQ", &empreinte_pc).unwrap();
        let mut f = b.client(&b.iphone).unwrap();
        assert!(client::associer(&mut f, &appli, autre.cle()).is_err());
        assert_eq!(b.hote.preuves_fausses.load(Ordering::Acquire), 1);
        assert!(b.hote.association.lock().unwrap().is_some());
        // Bon secret : réassocié sans demande au moteur, preuve du PC vérifiée.
        let mut f = b.client(&b.iphone).unwrap();
        client::associer(&mut f, &appli, en_cours.cle()).unwrap();
        assert!(b.hote.association.lock().unwrap().is_none());
        assert!(b.journal().contains("Association reprise : iPhone"));
        // Association terminée : la demande ordinaire passe de nouveau sans préambule.
        let mut f = b.client(&b.iphone).unwrap();
        client::envoyer(&mut f, b"MBSEQ1\n").unwrap();
        assert!(client::ligne(&mut f).unwrap().starts_with("MBSEQ "));
    }

    /// Clé de propriétaire : un appareil appairé l'enregistre avec l'attestation de ce PC ; un
    /// nouveau téléphone inconnu reconnaît le PC par l'attestation, s'y fait admettre, liste les
    /// appareils du propriétaire, retire l'ancien, puis remplace la clé. Rien d'autre ne passe.
    #[test]
    fn cle_de_proprietaire_admet_retire_et_remplace() {
        use accio_pc_securite::proprietaire::{CLE, Proprietaire, SIGNATURE};
        let b = Banc::nouveau();
        let pq_pc = pc_hybride(&b).empreinte();
        let moteur = preuve::empreinte(&b.hote.pc.certificat);
        let appli = signataire_mldsa();
        let cle = Proprietaire::depuis_entropie(&[9; 16]).unwrap();
        let id = |p: &Proprietaire| hex(&p.identifiant());
        let enregistrer = |qui: &Certifie, p: &Proprietaire, pq: &[u8; 32]| {
            let mut corps = p.publique();
            corps.extend(p.signer(Acte::Attestation, pq, &moteur).unwrap());
            let mut f = b.client(qui).unwrap();
            client::proprietaire(
                &mut f,
                &appli,
                &format!("enregistrer {}", corps.len()),
                &corps,
            )
        };
        let nouveau = Certifie::nouveau("iphone-3");
        let sans_epingle = |qui: &Certifie| {
            client::connecter_sans_epinglage(b.serveur.adresse(), qui.certificat.clone(), qui.cle())
                .unwrap()
        };
        // Sans clé connue, l'inconnu n'entre pas.
        assert!(b.refuse(&nouveau));
        // Attestation d'une autre identité : refus, rien n'est gardé.
        assert_eq!(enregistrer(&b.iphone, &cle, &[0; 32]).unwrap(), "refus");
        assert!(!b.hote.registre.actif());
        assert_eq!(enregistrer(&b.iphone, &cle, &pq_pc).unwrap(), "ok");
        assert!(b.hote.registre.actif());
        // Un inconnu reconnaît le PC par l'attestation, liée à l'identité qu'il prouve.
        let mut f = sans_epingle(&nouveau);
        let r = client::proprietaire(&mut f, &appli, &format!("attestation {}", id(&cle)), &[])
            .unwrap();
        assert_eq!(r, format!("attestation {SIGNATURE}"));
        let attestation = client::octets(&mut f, SIGNATURE).unwrap();
        let pc: Value = serde_json::from_str(&client::ligne(&mut f).unwrap()).unwrap();
        assert_eq!(pc["empreinte"], hex(&moteur));
        assert_eq!(pc["nom"], "PC");
        assert!(
            proprietaire::verifier(
                &cle.publique(),
                Acte::Attestation,
                &pq_pc,
                &moteur,
                &attestation
            )
            .is_ok()
        );
        let mut f = sans_epingle(&nouveau);
        assert_eq!(
            client::proprietaire(
                &mut f,
                &appli,
                &format!("attestation {}", "00".repeat(32)),
                &[]
            )
            .unwrap(),
            "inconnu"
        );
        // Rien d'autre pour l'inconnu : ni demande ordinaire, ni enregistrement.
        let mut f = sans_epingle(&nouveau);
        client::prouver(&mut f, &appli).unwrap();
        client::envoyer(&mut f, b"MBSEQ1\n").unwrap();
        assert_eq!(client::ligne(&mut f).unwrap(), "ACCIOASSOC3 refus");
        assert_eq!(enregistrer(&nouveau, &cle, &pq_pc).unwrap(), "refus");
        let admettre = |p: &Proprietaire, valeur: Option<[u8; 32]>| {
            let mut f = sans_epingle(&nouveau);
            let ex = client::exportateur_proprietaire(&f).unwrap();
            let lie = valeur.unwrap_or_else(|| preuve::empreinte(&nouveau.certificat));
            let sig = p.signer(Acte::Admission, &ex, &lie).unwrap();
            client::proprietaire(
                &mut f,
                &appli,
                &format!("admettre {} {}", id(&cle), sig.len()),
                &sig,
            )
        };
        // Autre clé, ou signature pour un autre certificat : refus.
        let autre = Proprietaire::depuis_entropie(&[10; 16]).unwrap();
        assert_eq!(admettre(&autre, None).unwrap(), "refus");
        assert_eq!(admettre(&cle, Some([0; 32])).unwrap(), "refus");
        // Signature juste sans demande d'accès au moteur : refus après l'attente.
        assert_eq!(admettre(&cle, None).unwrap(), "refus");
        b.hote
            .demandes
            .lock()
            .unwrap()
            .push(nouveau.certificat.to_vec());
        assert_eq!(admettre(&cle, None).unwrap(), "ok");
        let ancien = hex(&preuve::empreinte(&b.iphone.certificat));
        let moi = hex(&preuve::empreinte(&nouveau.certificat));
        assert_eq!(
            b.hote.registre.appareils(&cle.identifiant()),
            vec![ancien.clone(), moi.clone()]
        );
        // Désormais appairé : la liste des appareils du propriétaire.
        let mut f = b.client(&nouveau).unwrap();
        let r =
            client::proprietaire(&mut f, &appli, &format!("appareils {}", id(&cle)), &[]).unwrap();
        let n = r.strip_prefix("appareils ").unwrap().parse().unwrap();
        let liste: Value = serde_json::from_slice(&client::octets(&mut f, n).unwrap()).unwrap();
        assert_eq!(liste[0]["id"], ancien);
        assert_eq!(liste[0]["nom"], "iPhone");
        assert_eq!(liste[1]["moi"], true);
        // Retrait de l'ancien téléphone par la clé, lié à la connexion et à la cible.
        let retirer = |p: &Proprietaire, cible: &str, signee: &str| {
            let mut f = b.client(&nouveau).unwrap();
            let ex = client::exportateur_proprietaire(&f).unwrap();
            let sig = p
                .signer(Acte::Retrait, &ex, &hex_preuve(signee).unwrap())
                .unwrap();
            client::proprietaire(
                &mut f,
                &appli,
                &format!("retirer {} {cible} {}", id(&cle), sig.len()),
                &sig,
            )
        };
        assert_eq!(retirer(&cle, &ancien, &moi).unwrap(), "refus");
        assert_eq!(retirer(&autre, &ancien, &ancien).unwrap(), "refus");
        // Inconnu de ce PC : rien à retirer, mais jamais admis par la clé.
        let etranger = "ab".repeat(32);
        assert_eq!(retirer(&cle, &etranger, &etranger).unwrap(), "inconnu");
        assert!(b.hote.registre.retire(&[0xab; 32]));
        let seq = |qui: &Certifie| {
            let mut f = b.client(qui).unwrap();
            client::prouver(&mut f, &appli).unwrap();
            client::envoyer(&mut f, b"MBSEQ1\n").unwrap();
            client::ligne(&mut f).unwrap()
        };
        assert!(seq(&b.iphone).starts_with("MBSEQ "));
        assert_eq!(retirer(&cle, &ancien, &ancien).unwrap(), "ok");
        // Retiré : plus rien d'ordinaire, comme tout inconnu.
        assert_eq!(seq(&b.iphone), "ACCIOASSOC3 refus");
        assert_eq!(
            b.hote.registre.appareils(&cle.identifiant()),
            vec![moi.clone()]
        );
        // Jamais réadmis par la clé, même signée juste et avec une demande d'accès au moteur
        // (téléphone perdu qui reçoit encore la clé par le Trousseau iCloud).
        let perdu = preuve::empreinte(&b.iphone.certificat);
        b.hote
            .demandes
            .lock()
            .unwrap()
            .push(b.iphone.certificat.to_vec());
        let mut f = sans_epingle(&b.iphone);
        let ex = client::exportateur_proprietaire(&f).unwrap();
        let sig = cle.signer(Acte::Admission, &ex, &perdu).unwrap();
        assert_eq!(
            client::proprietaire(
                &mut f,
                &appli,
                &format!("admettre {} {}", id(&cle), sig.len()),
                &sig,
            )
            .unwrap(),
            "retire"
        );
        assert!(b.hote.registre.retire(&perdu));
        assert!(
            b.journal()
                .contains("appareil retiré de ce PC, admission refusée")
        );
        assert_eq!(seq(&b.iphone), "ACCIOASSOC3 refus");
        b.hote.demandes.lock().unwrap().clear();
        // Remplacement : l'ancienne clé signe la nouvelle, la nouvelle atteste ce PC.
        let remplacer = |vieille: &Proprietaire, nouvelle: &Proprietaire, pq: &[u8; 32]| {
            let mut f = b.client(&nouveau).unwrap();
            let ex = client::exportateur_proprietaire(&f).unwrap();
            let mut corps = nouvelle.publique();
            corps.extend(nouvelle.signer(Acte::Attestation, pq, &moteur).unwrap());
            corps.extend(
                vieille
                    .signer(Acte::Remplacement, &ex, &nouvelle.identifiant())
                    .unwrap(),
            );
            assert_eq!(corps.len(), CLE + 2 * SIGNATURE);
            client::proprietaire(
                &mut f,
                &appli,
                &format!("remplacer {} {}", id(&cle), corps.len()),
                &corps,
            )
        };
        let suivante = Proprietaire::depuis_entropie(&[11; 16]).unwrap();
        assert_eq!(remplacer(&autre, &suivante, &pq_pc).unwrap(), "refus");
        assert_eq!(remplacer(&cle, &suivante, &[0; 32]).unwrap(), "refus");
        assert_eq!(remplacer(&cle, &suivante, &pq_pc).unwrap(), "ok");
        assert!(b.hote.registre.cle(&cle.identifiant()).is_none());
        assert_eq!(
            b.hote.registre.appareils(&suivante.identifiant()),
            vec![moi]
        );
        let journal = b.journal();
        assert!(journal.contains("Clé de propriétaire enregistrée par iPhone"));
        assert!(journal.contains("iPhone 3 admis sur ce PC"));
        assert!(journal.contains("Appareil retiré depuis iPhone 3 avec la clé de propriétaire"));
        assert!(journal.contains("Clé de propriétaire remplacée depuis iPhone 3"));
    }

    #[test]
    fn preuve_hybride_dans_les_deux_sens() {
        let b = Banc::nouveau();
        let appli = signataire_mldsa();
        // PC sans identité ML-DSA-87 : il répond sans preuve, la demande suit.
        let mut f = b.client(&b.iphone).unwrap();
        let (retenue, pc) = client::prouver(&mut f, &appli).unwrap();
        assert_eq!((retenue, pc), (Retenue::Non as u8, None));
        client::envoyer(&mut f, b"MBSEQ1\n").unwrap();
        assert!(client::ligne(&mut f).unwrap().starts_with("MBSEQ "));
        let cle_pc = pc_hybride(&b);
        for (pq, attendu) in [
            (IdentitePq::Aucune, Retenue::Non),
            (IdentitePq::EnAttente(appli.empreinte()), Retenue::EnAttente),
            (IdentitePq::Confirmee(appli.empreinte()), Retenue::Confirmee),
        ] {
            *b.hote.pq.lock().unwrap() = pq;
            let mut f = b.client(&b.iphone).unwrap();
            let (retenue, pc) = client::prouver(&mut f, &appli).unwrap();
            assert_eq!(retenue, attendu as u8);
            let pc = pc.expect("preuve du PC");
            assert_eq!(preuve::empreinte(&pc.certificat), cle_pc.empreinte());
            client::envoyer(&mut f, b"MBSEQ1\n").unwrap();
            assert!(client::ligne(&mut f).unwrap().starts_with("MBSEQ "));
        }
        // Une ancienne appli, sans préambule, passe tant que rien n'est confirmé.
        *b.hote.pq.lock().unwrap() = IdentitePq::EnAttente(appli.empreinte());
        assert!(!b.refuse(&b.iphone));
    }

    #[test]
    fn appareil_passe_a_mldsa87_doit_prouver_avec_sa_cle() {
        let b = Banc::nouveau();
        pc_hybride(&b);
        let appli = signataire_mldsa();
        *b.hote.pq.lock().unwrap() = IdentitePq::Confirmee(appli.empreinte());
        // Clé classique seule : refusée, sans repli.
        assert!(b.refuse(&b.iphone));
        assert!(
            b.journal().contains("preuve post-quantique absente"),
            "{}",
            b.journal()
        );
        // Preuve d'une autre clé ML-DSA-87 : refusée.
        let mut f = b.client(&b.iphone).unwrap();
        assert!(client::prouver(&mut f, &signataire_mldsa()).is_err());
        // Preuve rejouée d'une autre connexion : refusée, l'exportateur diffère.
        let ancienne = appli
            .prouver(Role::Appareil, &[0; preuve::EXPORTATEUR])
            .unwrap();
        let mut f = b.client(&b.iphone).unwrap();
        let corps = ancienne.encoder();
        let mut message = format!("{ENTETE_PREUVE}{}\n", corps.len()).into_bytes();
        message.extend(corps);
        client::envoyer(&mut f, &message).unwrap();
        assert!(client::ligne(&mut f).is_err());
        // La bonne clé passe.
        let mut f = b.client(&b.iphone).unwrap();
        assert_eq!(
            client::prouver(&mut f, &appli).unwrap().0,
            Retenue::Confirmee as u8
        );
        // Sonde d'accessibilité (poignée de main puis fermeture) : simple fermeture journalisée
        // comme avant, sans passer par les refus (qui ne journalisent pas « interrompu »).
        drop(b.client(&b.iphone).unwrap());
        let fin = Instant::now() + Duration::from_secs(5);
        while !b.journal().contains("interrompu (connexion fermée)") && Instant::now() < fin {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            b.journal().contains("interrompu (connexion fermée)"),
            "{}",
            b.journal()
        );
    }

    #[test]
    fn canal_refuse_les_clients_sans_echange_hybride() {
        use rustls::{ClientConfig, ClientConnection, StreamOwned};
        for groupes in [
            &[rustls::NamedGroup::secp256r1][..],
            &[rustls::NamedGroup::X25519],
            &[rustls::NamedGroup::X25519, rustls::NamedGroup::secp384r1],
        ] {
            let b = Banc::nouveau();
            let mut fournisseur = rustls::crypto::aws_lc_rs::default_provider();
            fournisseur
                .kx_groups
                .retain(|g| groupes.contains(&g.name()));
            let epingle = Arc::new(crate::moteur::CertificatEpingle {
                attendu: b.hote.pc.certificat.clone(),
                algorithmes: fournisseur.signature_verification_algorithms,
            });
            let config = ClientConfig::builder_with_provider(Arc::new(fournisseur))
                .with_protocol_versions(&[&rustls::version::TLS13])
                .unwrap()
                .dangerous()
                .with_custom_certificate_verifier(epingle)
                .with_client_auth_cert(vec![b.iphone.certificat.clone()], b.iphone.cle())
                .unwrap();
            let connexion =
                ClientConnection::new(Arc::new(config), "accio-pc".try_into().unwrap()).unwrap();
            let socket = TcpStream::connect(b.serveur.adresse()).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut flux = BufReader::new(StreamOwned::new(connexion, socket));
            // Appareil appairé, mais échange classique : refusé avant toute demande
            let refuse = client::envoyer(&mut flux, b"MBSEQ1\n").is_err()
                || client::ligne(&mut flux).is_err();
            assert!(refuse, "{groupes:?} accepté");
            let fin = Instant::now() + Duration::from_secs(5);
            while !b.journal().contains("hybride") && Instant::now() < fin {
                std::thread::sleep(Duration::from_millis(20));
            }
            assert!(
                b.journal()
                    .contains("client sans échange TLS 1.3 hybride post-quantique"),
                "{}",
                b.journal()
            );
        }
    }

    #[test]
    fn seuls_les_appareils_appaires() {
        let b = Banc::nouveau();
        // Certificat inconnu
        assert!(b.refuse(&Certifie::nouveau("inconnu")));
        // Retiré du moteur : refusé aussitôt
        assert!(!b.refuse(&b.iphone));
        b.hote.appareils.lock().expect("verrou").clear();
        assert!(b.refuse(&b.iphone));
        // Faux PC : l'appareil refuse son certificat
        let faux = client::connecter(
            b.serveur.adresse(),
            Certifie::nouveau("faux").certificat,
            b.iphone.certificat.clone(),
            b.iphone.cle(),
        );
        assert!(faux.is_err());
        // Sans certificat d'appareil
        let fournisseur = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let epingle = Arc::new(crate::moteur::CertificatEpingle {
            attendu: b.hote.pc.certificat.clone(),
            algorithmes: fournisseur.signature_verification_algorithms,
        });
        let config = rustls::ClientConfig::builder_with_provider(fournisseur)
            .with_safe_default_protocol_versions()
            .expect("TLS")
            .dangerous()
            .with_custom_certificate_verifier(epingle)
            .with_no_client_auth();
        let nom = rustls::pki_types::ServerName::try_from("accio-pc").expect("nom");
        let mut conn = rustls::ClientConnection::new(Arc::new(config), nom).expect("connexion TLS");
        let mut sock = TcpStream::connect(b.serveur.adresse()).expect("connexion");
        sock.set_read_timeout(Some(Duration::from_secs(5)))
            .expect("délai");
        let mut refuse = false;
        for _ in 0..10 {
            if conn.complete_io(&mut sock).is_err() {
                refuse = true;
                break;
            }
            if !conn.is_handshaking() {
                let mut f = rustls::Stream::new(&mut conn, &mut sock);
                let _ = f.write_all(b"MBSEQ1\n");
                let mut r = [0u8; 8];
                refuse = !matches!(f.read(&mut r), Ok(n) if n > 0);
                break;
            }
        }
        assert!(refuse);
        assert!(b.journal().contains("connexion refusée"));
    }

    fn ecran_releve_essai() -> EtatEcran {
        EtatEcran {
            pilote: true,
            ecrans_pc: 0,
            largeur: 0,
            hauteur: 0,
            releve: 1,
            ..Default::default()
        }
    }

    #[test]
    fn synchronisation() {
        let b = Banc::nouveau();
        let mut f = b.client(&b.iphone).expect("connexion");
        client::envoyer(
            &mut f,
            b"ACCIO1\n{\"type\":\"bonjour\",\"protocole\":1,\"appli\":\"0.13.0\"}\n",
        )
        .expect("envoi");
        let bonjour = client::attendre_message(&mut f, |_| true).expect("bonjour");
        assert_eq!(
            bonjour,
            json!({"type": "bonjour", "protocole": 1, "pc": env!("CARGO_PKG_VERSION"),
                   "appareil": "iPhone"})
        );
        let pc = client::attendre_message(&mut f, |m| m["type"] == "pc.etat").expect("pc.etat");
        assert_eq!(pc["nom"], "PC");
        let v1 = pc["version"].as_u64().expect("version");
        // Écran pas encore relevé : aucun mode
        let modes =
            client::attendre_message(&mut f, |m| m["type"] == "ecran.modes").expect("modes");
        assert_eq!(modes["modes"], json!({}));
        assert_eq!(modes["choix"], Value::Null);
        assert!(modes["version"].as_u64().expect("version") > v1);

        // Relevé : aucun écran branché au PC
        *b.hote.ecran.lock().expect("verrou") = Some(ecran_releve_essai());
        let modes =
            client::attendre_message(&mut f, |m| m["type"] == "ecran.modes").expect("modes");
        assert_eq!(
            modes["modes"],
            json!({"eteint": "ok", "cote": "aucun_ecran", "meme": "aucun_ecran",
                   "telquel": "aucun_ecran"})
        );

        // Choix : gardé, mode appliqué et raison du repli
        client::envoyer(
            &mut f,
            b"{\"type\":\"ecran.choix\",\"id\":1,\"mode\":\"cote\",\"version\":1000}\n",
        )
        .expect("envoi");
        let r = client::attendre_message(&mut f, |m| m["type"] == "ecran.choix").expect("choix");
        assert_eq!(
            r,
            json!({"type": "ecran.choix", "id": 1, "choix": "cote", "mode": "eteint",
                   "raison": "aucun_ecran", "version": 1000})
        );
        assert_eq!(b.hote.choix("iPhone"), Some(Mode::Cote));
        let modes =
            client::attendre_message(&mut f, |m| m["type"] == "ecran.modes").expect("modes");
        assert_eq!(modes["choix"], "cote");
        // Choix en retard : écarté
        client::envoyer(
            &mut f,
            b"{\"type\":\"ecran.choix\",\"id\":2,\"mode\":\"meme\",\"version\":999}\n",
        )
        .expect("envoi");
        let r = client::attendre_message(&mut f, |m| m["type"] == "ecran.choix").expect("choix");
        assert_eq!(r["ignore"], true);
        assert_eq!(r["choix"], "cote");
        assert_eq!(r["version"], 1000);
        assert_eq!(b.hote.choix("iPhone"), Some(Mode::Cote));

        // La qualité est confirmée avec le mode avant l’ouverture du flux.
        b.hote.image.lock().unwrap().qualite = accio_pc_protocole::ecran::Qualite::Hd;
        client::envoyer(&mut f, b"{\"type\":\"ecran.choix\",\"id\":12,\"mode\":\"eteint\",\"version\":1001,\"taille\":[2160,3840]}\n").unwrap();
        let r = client::attendre_message(&mut f, |m| m["id"] == 12).unwrap();
        assert_eq!(r["taille"], json!([1080, 1920]));
        assert_eq!(r["mode"], "eteint");
        client::envoyer(&mut f, b"{\"type\":\"ecran.choix\",\"id\":13,\"mode\":\"cote\",\"version\":1002,\"taille\":[0,1]}\n").unwrap();
        let r = client::attendre_message(&mut f, |m| m["id"] == 13).unwrap();
        assert_eq!(r["erreur"], "taille_invalide");
        assert_eq!(b.hote.choix("iPhone"), Some(Mode::Eteint));

        // Ping, message inconnu, illisible
        client::envoyer(&mut f, b"{\"type\":\"ping\",\"id\":3}\n").expect("envoi");
        let r = client::attendre_message(&mut f, |m| m["type"] == "pong").expect("pong");
        assert_eq!(r["id"], 3);
        client::envoyer(&mut f, b"{\"type\":\"autre\",\"id\":4}\npas du JSON\n").expect("envoi");
        let r = client::attendre_message(&mut f, |m| m["type"] == "erreur").expect("erreur");
        assert_eq!(r, json!({"type": "erreur", "id": 4, "erreur": "inconnu"}));
        let r = client::attendre_message(&mut f, |m| m["type"] == "erreur").expect("erreur");
        assert_eq!(r["erreur"], "illisible");

        // État du PC changé, événement
        *b.hote.etat.lock().expect("verrou") = json!({"nom": "PC", "moteur": "en_session"});
        let pc = client::attendre_message(&mut f, |m| m["type"] == "pc.etat").expect("pc.etat");
        assert_eq!(pc["moteur"], "en_session");
        assert!(pc["version"].as_u64().expect("version") > v1);
        b.evenements.signaler("verrouillage");
        let e =
            client::attendre_message(&mut f, |m| m["type"] == "pc.evenement").expect("événement");
        assert_eq!(e["evenement"], "verrouillage");

        // Appareil retiré : connexion fermée
        b.hote.appareils.lock().expect("verrou").clear();
        let debut = Instant::now();
        assert!(client::attendre_message(&mut f, |_| false).is_err());
        assert!(debut.elapsed() < REVERIFICATION + Duration::from_secs(2));
    }

    #[test]
    fn capacites_sur_accio1() {
        let b = Banc::nouveau();
        let mut f = b.client(&b.iphone).expect("connexion");
        client::envoyer(&mut f, b"ACCIO1\n{\"type\":\"bonjour\",\"protocole\":7,\"protocole_min\":1,\"capacites\":[\"etat\",\"future\"]}\n").expect("envoi");
        let bonjour = client::attendre_message(&mut f, |_| true).expect("bonjour");
        client::envoyer(
            &mut f,
            b"{\"type\":\"ecran.choix\",\"id\":1,\"mode\":\"telquel\",\"version\":1}\n",
        )
        .expect("choix");
        let reponse = client::attendre_message(&mut f, |m| m["id"] == 1).expect("refus");
        assert_eq!(bonjour["capacites"], json!(["etat"]));
        assert_eq!(reponse["erreur"], "capacite_absente");
        assert_eq!(b.hote.choix("iPhone"), None);
        let mut incompatible = b.client(&b.iphone).expect("connexion");
        client::envoyer(&mut incompatible, b"ACCIO1\n{\"type\":\"bonjour\",\"protocole\":7,\"protocole_min\":2,\"capacites\":[]}\n").expect("envoi");
        assert_eq!(
            client::attendre_message(&mut incompatible, |_| true).expect("refus"),
            json!({"type": "mise_a_jour", "qui": "pc"})
        );
        assert!(ferme(&mut incompatible));
    }

    #[test]
    fn bonjour_et_mise_a_jour() {
        let b = Banc::nouveau();
        // Appli trop ancienne
        let mut f = b.client(&b.iphone).expect("connexion");
        client::envoyer(&mut f, b"ACCIO1\n{\"type\":\"bonjour\",\"protocole\":0}\n")
            .expect("envoi");
        let r = client::attendre_message(&mut f, |_| true).expect("réponse");
        assert_eq!(r, json!({"type": "mise_a_jour", "qui": "appli"}));
        assert!(ferme(&mut f));
        // Appli plus récente : le PC répond avec sa version
        let mut f = b.client(&b.iphone).expect("connexion");
        client::envoyer(&mut f, b"ACCIO1\n{\"type\":\"bonjour\",\"protocole\":7}\n")
            .expect("envoi");
        let r = client::attendre_message(&mut f, |_| true).expect("réponse");
        assert_eq!(r["protocole"], PROTOCOLE);
        // Sans bonjour
        let mut f = b.client(&b.iphone).expect("connexion");
        client::envoyer(&mut f, b"ACCIO1\n{\"type\":\"ping\",\"id\":1}\n").expect("envoi");
        let r = client::attendre_message(&mut f, |_| true).expect("réponse");
        assert_eq!(r["erreur"], "bonjour_attendu");
    }

    #[test]
    fn arret_du_service() {
        let b = Banc::nouveau();
        let mut f = b.client(&b.iphone).expect("connexion");
        client::envoyer(&mut f, b"ACCIO1\n{\"type\":\"bonjour\",\"protocole\":1}\n")
            .expect("envoi");
        client::attendre_message(&mut f, |m| m["type"] == "ecran.modes").expect("modes");
        b.evenements.signaler("arret");
        let e =
            client::attendre_message(&mut f, |m| m["type"] == "pc.evenement").expect("événement");
        assert_eq!(e["evenement"], "arret");
        b.serveur.arreter();
        assert!(client::attendre_message(&mut f, |_| false).is_err());
        assert!(TcpStream::connect(b.serveur.adresse()).is_err());
    }

    /// Code manuel : pendant une association, un appareil inconnu qui ne connaît pas encore le
    /// certificat du PC prouve le code sur une connexion hybride ; le PC prouve à son tour, puis
    /// envoie ce que porte le QR code. 5 preuves fausses annulent. Rien d'autre ne passe.
    #[test]
    fn code_manuel_par_le_canal() {
        let b = Banc::nouveau();
        pc_hybride(&b);
        let appli = signataire_mldsa();
        let nouveau = Certifie::nouveau("iphone-2");
        let essayer = |code: &str| {
            let mut f = client::connecter_sans_epinglage(
                b.serveur.adresse(),
                nouveau.certificat.clone(),
                nouveau.cle(),
            )?;
            client::code(&mut f, &appli, code)
        };
        // Sans association : l'appareil inconnu est refusé.
        assert!(essayer("AAAAAAAAAAAA").is_err());
        let empreinte_pc = preuve::empreinte(&b.hote.pc.certificat);
        let en_cours = Arc::new(EnCours::nouvelle("ABCDEFGHIJKLMNOP", &empreinte_pc).unwrap());
        *b.hote.association.lock().unwrap() = Some(Arc::clone(&en_cours));
        // Association sans code : aucun.
        assert_eq!(
            essayer("AAAAAAAAAAAA").unwrap(),
            Err(code_manuel::Refus::AucunCode)
        );
        // Sans le préambule hybride : refus.
        let mut f = client::connecter_sans_epinglage(
            b.serveur.adresse(),
            nouveau.certificat.clone(),
            nouveau.cle(),
        )
        .unwrap();
        client::envoyer(&mut f, b"ACCIOCODE2\n").unwrap();
        assert_eq!(client::ligne(&mut f).unwrap(), "ACCIOASSOC3 refus");
        let code = Arc::new(
            CodeManuel::nouveau(&json!({"secret": "SECRET", "port": 47989})).expect("code"),
        );
        *b.hote.code.lock().unwrap() = Some(Arc::clone(&code));
        let saisi = code_manuel::normaliser(&code.affichage()).expect("code");
        let contenu = essayer(&saisi).unwrap().expect("accepté");
        assert_eq!(contenu["secret"], "SECRET");
        // Annulé après 5 preuves fausses : le service en est prévenu
        let autre = Arc::new(CodeManuel::nouveau(&json!({})).expect("code"));
        *b.hote.code.lock().unwrap() = Some(Arc::clone(&autre));
        let faux = if code_manuel::normaliser(&autre.affichage()).as_deref() == Some("AAAAAAAAAAAA")
        {
            "BBBBBBBBBBBB"
        } else {
            "AAAAAAAAAAAA"
        };
        for restants in (1..code_manuel::ESSAIS_MAX).rev() {
            assert_eq!(
                essayer(faux).unwrap(),
                Err(code_manuel::Refus::CodeFaux { restants })
            );
        }
        assert_eq!(essayer(faux).unwrap(), Err(code_manuel::Refus::CodeAnnule));
        assert!(b.hote.annule.load(Ordering::Acquire));
        // Ni le code ni le contenu au journal ; l'association en cours n'a rien approuvé.
        let journal = b.journal();
        assert!(journal.contains("code manuel prouvé"));
        assert!(!journal.contains(&saisi));
        assert!(!journal.contains("SECRET"));
        assert!(b.hote.appareil(&nouveau.certificat).unwrap().is_none());
    }

    #[test]
    fn lignes() {
        let mut l = BufReader::new(&b"MBSEQ1\r\nabc"[..]);
        assert_eq!(
            lire_ligne(&mut l, 32).expect("ligne"),
            Some("MBSEQ1".into())
        );
        assert!(lire_ligne(&mut l, 32).is_err());
        let mut l = BufReader::new(&b""[..]);
        assert_eq!(lire_ligne(&mut l, 32).expect("fin"), None);
        let mut l = BufReader::new(&b"0123456789\n"[..]);
        assert!(lire_ligne(&mut l, 5).is_err());
        assert_eq!(vers_crlf("a\nb\r\nc"), "a\r\nb\r\nc");
    }
}
