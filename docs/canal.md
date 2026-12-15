# Canal entre le service et l'interface

Contrat commun au service (`src/service.rs` et ses modules) et à l'interface (Slint). Version 1,
2026-12-03. Tout changement incompatible augmente `protocole`. Serveur : `src/canal.rs` (transport)
et `src/coeur.rs` (état, demandes).

## Transport

- Canal nommé local `\\.\pipe\AccioPC.Interface`, en mode message, avec plusieurs clients possibles
  (fenêtre et icône de notification). Créé par le service. Connexions par le réseau refusées
  (`PIPE_REJECT_REMOTE_CLIENTS`).
- Droits : système (tout) ; administrateurs et compte de l'utilisateur ouvert à la console (son
  SID, lu sur le jeton de la session) : lire et écrire, **sans** créer d'instance du tube
  (`FILE_APPEND_DATA` retiré, masque `0x12019b`). Aucun autre compte, aucun « Tout le monde ».
- À chaque changement de session, les droits du tube sont remplacés pour le nouveau compte
  (`SetSecurityInfo` sur une instance : ils valent pour tout le tube), et les clients d'une autre
  session sont déconnectés. Le service garde toujours une instance ouverte : personne ne peut
  prendre le nom entre deux connexions. Il crée la première avec `FILE_FLAG_FIRST_PIPE_INSTANCE` :
  un programme qui aurait pris le nom avant lui est détecté (journal « déjà pris »).
- Le service vérifie aussi le client à la connexion (`GetNamedPipeClientSessionId`) : il doit être
  dans la session de la console. Un client de la session 0 est refusé (vérifié le 2026-12-03).
- Le client vérifie que le serveur est en session 0 (`GetNamedPipeServerSessionId`) : sinon un
  programme ordinaire a pris le nom et pourrait envoyer un faux lien de connexion.
- **Client Rust fourni** : `canal::Client::connecter(délai)`, `envoyer(&Value)`,
  `recevoir(délai) -> Option<Value>` ; lecture et écriture possibles depuis deux fils. Un autre
  client ouvre le tube avec `GENERIC_READ | FILE_WRITE_DATA | FILE_WRITE_ATTRIBUTES` (pas
  `GENERIC_WRITE`, qui contient le droit refusé), `FILE_FLAG_OVERLAPPED`,
  `SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION`, puis passe en `PIPE_READMODE_MESSAGE`.
- Messages : JSON en UTF-8, un objet par message, 64 Kio au plus. Un message plus long déconnecte
  le client ; une réponse plus longue est remplacée par une erreur. Un client qui ne lit plus
  (256 messages en attente, ou une écriture bloquée 5 s) est déconnecté.
- Le serveur accepte 16 clients simultanés et 8 demandes en cours par client. Un nouveau client dispose de 10 s pour envoyer son premier message. Ensuite un abonné peut attendre un événement sans envoyer de message de maintien. Windows fournit chaque message du tube en une opération complète, limitée à 64 Kio.
- Chaque demande est traitée sur un fil à part (8 en cours au plus par client) : une demande
  longue (`reparer`, `diagnostic.creer`) ne retarde ni les autres ni les événements.

## Échanges

Le service parle le premier :

```json
{"evenement":"bonjour","protocole":1,"version":"0.1.0"}
```

Demande de l'interface, toujours avec un `id` qu'elle choisit, et ses paramètres dans
`parametres` :

```json
{"id":7,"demande":"acces.connexion"}
{"id":8,"demande":"appareils.retirer","parametres":{"id":"<identifiant>"}}
```

Réponse du service, avec le même `id` :

```json
{"id":7,"ok":true,"donnees":{}}
{"id":7,"ok":false,"erreur":"texte court pour l'utilisateur"}
```

Les `erreur` sont des textes d'interface : courts, sans jargon ni nom technique (voir les règles
d'interface du `AGENTS.md`). Un message illisible reçoit `{"id":null,"ok":false,"erreur":"Demande
illisible."}`. Les événements du service n'ont pas d'`id`.

## Demandes

| Demande | Paramètres | Données de la réponse |
|---|---|---|
| `etat` | — | l'état complet (ci-dessous, sans `evenement`) |
| `abonner` | — | rien ; ensuite chaque changement arrive en événement `etat` |
| `acces.connexion` | — | rien ; le lien arrive dans l'état (`acces.lien`), en 5 à 10 s |
| `acces.prolonger`, `acces.pause`, `acces.reprise`, `acces.deconnexion` | — | rien |
| `acces.rappel_vu` | — | rien ; `acces.appareil_reste_liste` repasse à faux |
| `association.demarrer` | — | `{"qr_svg":"…","code":"ABCD-EFGH-JKLM","expire_a":<secondes Unix>}` |
| `association.annuler` | — | rien |
| `appareils.retirer` | `{"id":"<identifiant>"}` | rien |
| `reglages.ecrire` | `{"cle":"…","valeur":…}` avec `id` pour le nom d’un appareil | rien |
| `reglages.politique` | aucun, lecture seule | `true` si la politique Accio est vérifiée et appliquée, `false` si elle est disponible, `null` si indisponible |
| `diagnostic.creer` | — | `{"chemin":"…"}` |
| `reparer` | — | rien ; remet pare-feu et dossier en état, relance moteur et pont |

- L'interface ouvre le lien d'accès partout **déjà publié** dans l'état : le pont en prépare un tout
  seul au démarrage, et `acces.connexion` en force un neuf qui rend l'ancien inutilisable. Elle
  n'envoie `acces.connexion` que s'il n'y a pas de lien, ou s'il a expiré.
- `association.demarrer` relance une association s'il y en a une : nouveau QR code et nouveau code.
  `code` : le code manuel (conception 4.2), à afficher tel quel à côté du QR code pour l'iPhone qui
  ne peut pas le lire. Même durée que le QR code, un seul usage ; annulé avec l'association après
  5 preuves fausses du code ou 5 preuves d'association fausses (`association.etat` : `bloquee`). Échange : `docs/collage.md`. L'appareil
  associé est nommé « iPhone », « iPhone 2 »… dans le moteur (nom unique : il sert aussi de clé à
  son choix d'écran).
- `diagnostic.creer` : rapport texte dans `<dossier du service>\Diagnostics`, lisible par
  l'utilisateur de la console, les 5 plus récents gardés. Sans adresse, ni lien, ni compte, ni nom
  du PC ou de l'utilisateur, ni code, ni texte collé (`src/diagnostic.rs`).
- Les réglages `demarrage_avec_windows` et `mises_a_jour_auto` reçoivent un booléen.
- Dans l’état, `reglages.image` contient `ecran_pc` (booléen) et `qualite` (`auto`, `1080p`, `1440p` ou `4k`). Les clés d’écriture correspondantes sont `ecran_pc` et `qualite`. L’absence de l’objet indique un ancien service. L’écran du PC doit être disponible pour activer le premier choix. La désactivation reste accessible après débranchement. La prise en compte a lieu à la prochaine négociation avec une appli compatible.
- Les réglages `nom_pc` et `nom_appareil` reçoivent un texte de 1 à 64 caractères. Pour un appareil, le champ `id` contient son identifiant stable. Le nom affiché est publié après enregistrement sur disque, dans la fenêtre et dans les réponses au téléphone. Le nom Windows, le nom réseau et les clés d’écran du moteur restent inchangés. Le nom d’origine rétablit l’affichage par défaut.

Textes d'erreur possibles : « Demande inconnue. », « Demande illisible. », « Le PC se prépare.
Réessayez dans un instant. », « Accès partout indisponible pour le moment. », « Aucun réseau. »,
« Association impossible pour le moment. », « Appareil introuvable. », « Retrait impossible.
Réessayez. », « Réglage inconnu. », « Valeur invalide. », « Rapport impossible à créer. »,
« Réparation incomplète. », « Trop de demandes en cours. », « Réponse trop longue. ».

## État

```json
{
  "evenement": "etat",
  "pc": {"nom": "Bureau"},
  "moteur": {"etat": "pret"},
  "session": {"active": false, "appareil": null, "definition": null},
  "acces": {"etat": "actif", "lien": null, "compte": "…", "nom": "…", "expiration": 0,
            "relais": true, "erreur": null, "appareil_reste_liste": false},
  "ecran": {"modes": {"eteint": "possible", "cote": "possible", "meme": "possible",
                      "telquel": "possible"}, "definition_pc": "2560 × 1440"},
  "appareils": [{"id": "…", "nom": "iPhone", "derniere_connexion": 0}],
  "association": {"etat": "aucune"},
  "reglages": {"demarrage_avec_windows": true, "mises_a_jour_auto": true}
}
```

- `moteur.etat` : `demarrage` (lancé, interface pas encore jointe), `pret`, `en_session`, `arrete`
  (il sera relancé), `erreur` (lancement impossible, ou interface muette 90 s).
- `session` : écrite par les commandes de début et de fin de session (`session-ecran`) ;
  `appareil` est le nom de l'appareil dans le moteur, `definition` « 2796 × 1290 à 120 Hz ».
- `acces.etat` : celui du pont réseau (`demarrage`, `connexion-requise`, `approbation-requise`,
  `actif`, `pause`), ou `indisponible` si le service tourne sans pont. Sans compte, une pause est
  prise en compte par le pont mais l'état reste `connexion-requise`. `lien`, `compte` et `nom` ne
  vont **qu'au canal** : jamais dans un journal ni un rapport.
- `acces.appareil_reste_liste` : vrai après une déconnexion, jusqu'à `acces.rappel_vu` (l'interface
  a dit à l'utilisateur que l'appareil reste dans la liste de son compte Tailscale). Gardé entre
  deux démarrages.
- `association.etat` : `aucune`, `attente`, `appaire` (avec `appareil`), `expiree`, `refusee`,
  `bloquee` (5 preuves fausses du code manuel ou du QR code : recommencer l'association).
- `appareils[].derniere_connexion` : début de la dernière session (secondes Unix), 0 si aucune.
- `ecran.modes` : `possible`, `aucun_ecran` ou `impossible` (conception, section 3.4). Relevés dans
  la session de la console au démarrage, à chaque changement de session, à chaque abonnement et
  après chaque session. Vide avant le premier relevé. `eteint`, `cote` et `meme` demandent
  l'écran virtuel ; `cote`, `meme` et `telquel`, un écran branché au PC.

## Versions et capacités (4 décembre 2026)

Le contrat reste en version 1. `protocole` annonce la version maximale, `protocole_min` la
minimale (1 si absent). Les deux parties retiennent le maximum de leur intersection ; sans
intersection, aucune commande métier n'est exécutée. Le numéro de version de l'application
(`version`, `pc`, `appli`) est informatif et ne décide jamais de la compatibilité.

La crate `protocole/` rassemble les offres, accords, commandes, enveloppes de réponses et valeurs
d'écran. Elle ne dépend que de Serde et serde_json, déjà utilisées dans le dépôt ; ni Windows,
ni moteur, ni service. `cargo test` à la racine inclut ses tests. Les objets de données métier
restent extensibles : ignorer les champs inconnus, refuser une commande inconnue sans déconnexion.

Le service annonce désormais :

```json
{"evenement":"bonjour","protocole":1,"protocole_min":1,"version":"0.1.0","capacites":["etat","collage","ecran_modes"],"negociation":true}
```

La liste de cet exemple est abrégée. Le nouveau client répond avant toute autre commande :

```json
{"id":1,"demande":"bonjour","parametres":{"protocole":7,"protocole_min":1,"capacites":["etat","future"]}}
{"id":1,"ok":true,"donnees":{"protocole":1,"capacites":["etat"]}}
```

Les capacités retenues sont l'intersection, triée et dédoublonnée. Une capacité inconnue du socle
est ignorée. Liste vide : aucune capacité optionnelle. Liste absente : capacités historiques v1,
pour les anciens clients uniquement. Au plus 64 noms de 1 à 64 octets, lettres minuscules ASCII,
chiffres, `_` et `.`. Ce sont des identifiants de protocole, pas des textes d'interface.

Un ancien client peut envoyer directement sa première commande : le serveur fixe alors v1 et
les capacités historiques. Un nouveau client recevant un ancien bonjour sans `negociation:true`
ne lui envoie pas `bonjour` ; `Client::negocier` calcule le contrat historique localement. Une
négociation échouée interdit les commandes métier sur cette connexion. Aucun second bonjour
n'est accepté après le premier, même refusé, ou après une commande : ouvrir un nouveau canal.
La décision se fait avant le lancement des fils des commandes, donc sans course avec eux.

Les nouveaux refus portent un `code`, sans nouveau texte d'écran :

```json
{"id":2,"ok":false,"code":"capacite_absente"}
```

Codes : `negociation_illisible` (offre invalide), `appli_ancienne`, `socle_ancien`,
`negociation_terminee`, `negociation_refusee`, `capacite_absente`, `indisponible` (état interne
inutilisable). Les erreurs métier existantes conservent leur champ `erreur`. Une capacité décrit
un contrat implémenté, pas une autorisation, ni la présence du matériel : consulter également
`ecran.modes`, `moteur.etat`, `acces.etat` et les états des composants. TLS et les droits du tube
continuent de décider qui peut se connecter. Une capacité ne contourne jamais ces contrôles.

### Catalogue du tube

Tous les messages ci-dessous existent en v1 ; seule la négociation explicite est nouvelle.
Les paramètres et données métier sont décrits dans les sections précédentes.

| Message | Sens | Capacité nécessaire |
|---|---|---|
| `bonjour`, réponse à `bonjour`, réponse de refus | Les deux | Aucune |
| `etat`, `abonner`, événement `etat` | Les deux | `etat` |
| `acces.connexion`, `acces.prolonger`, `acces.pause`, `acces.reprise`, `acces.deconnexion`, `acces.rappel_vu` | Appli vers socle | `pont_reseau` |
| `association.demarrer`, `association.annuler` | Appli vers socle | `association` |
| `appareils.retirer` | Appli vers socle | `appareils` |
| `reglages.ecrire` | Appli vers socle | `reglages` |
| `reglages.politique` | Appli vers socle | `reglages` |
| `diagnostic.creer` | Appli vers socle | `diagnostic` |
| `reparer` | Appli vers socle | `reparation` |

### Catalogue ACCIO1

Même négociation après TLS mutuel, avec l'en-tête `ACCIO1` puis un JSON par ligne :

```json
{"type":"bonjour","protocole":7,"protocole_min":1,"capacites":["etat","ecran_modes","evenements_session"],"appli":"essai"}
{"type":"bonjour","protocole":1,"protocole_min":1,"capacites":["ecran_modes","etat","evenements_session"],"pc":"0.1.0","appareil":"ClientEssai"}
```

Le serveur n'envoie que les familles d'événements retenues et refuse `ecran.choix` si
`ecran_modes` manque. `ping` et les refus restent disponibles avec une liste vide. L'ancien
bonjour sans minimum ni capacités reçoit exactement son ancienne réponse et tous ses événements.

| Message v1 | Sens | Capacité | Exemple de contenu après l'enveloppe |
|---|---|---|---|
| `bonjour` | Les deux | Aucune | Offres et accord ci-dessus |
| `pc.etat` | PC vers appli | `etat` | `{"version":1,"nom":"Bureau","moteur":"pret","session":{"active":false},"acces":{"etat":"pause","expiration":0},"appareils":[]}` |
| `ecran.modes` | PC vers appli | `ecran_modes` | `{"version":2,"modes":{"telquel":"ok"},"largeur":1920,"hauteur":1080,"choix":"telquel"}` |
| `ecran.choix` | Appli vers PC | `ecran_modes` | `{"id":3,"mode":"telquel","version":10}` |
| `ecran.choix` | PC vers appli | `ecran_modes` | `{"id":3,"choix":"telquel","mode":"telquel","raison":null,"version":10}` ; `ignore:true` si trop ancien |
| `pc.evenement` | PC vers appli | `evenements_session` | `{"evenement":"verrouillage"}` ; autres : `veille`, `deverrouillage`, `arret` |
| `ping`, `pong` | Appli puis PC | Aucune | `{"id":4}` |
| `erreur` | PC vers appli | Aucune | `{"id":3,"erreur":"capacite_absente"}` ; autres : `bonjour_attendu`, `illisible`, `inconnu`, `indisponible` |
| `mise_a_jour` | PC vers appli, puis fermeture | Aucune | `{"qui":"appli"}` si trop ancienne, `{"qui":"pc"}` si le minimum demandé dépasse le socle |

`docs/collage.md` détaille toutes les données d'état, modes et délais. `ecran_virtuel`,
`ecran_verrouillage`, `uac` et `manettes` annoncent les fonctions du socle associées au flux ;
ils n'ajoutent pas de commande à ces canaux. Le mode autonome les retire de son offre.
`collage` annonce les anciens échanges séparés : `MBCLIP1 <taille>` vers `OK`, `MBCOPY1` vers
`MBTEXT <taille>` et le texte, `MBSEQ1` vers `MBSEQ <compteur>`, `MBDIAG1 <taille>` vers `OK`.
Le diagnostic `MBDIAG1` exige aussi la capacité `diagnostic`. Le mode autonome ferme cette demande avant la lecture du rapport. Leur format v1 et leur authentification restent compatibles. Le code manuel `ACCIOCODE2` passe par
le même canal TLS hybride, pendant une association seulement, avant que l'appli connaisse le
certificat du PC ; détail dans `docs/collage.md`.

En mode autonome, le tube du compte inclut le numéro de session et le SID. Le client vérifie ces deux valeurs sur le processus serveur. Le service utilise toujours son tube en session 0. La demande `etat` et le message `pc.etat` indiquent `mode: autonome` ou `mode: service`. La valeur `pare_feu: regle_non_geree` signifie que le compte laisse les règles réseau à l’administrateur. Le moteur autonome conserve l’écran physique et propose le clavier, la souris et le collage.

Vérifications : `accio-pc essai-canal versions`, `accio-pc essai-collage <adresse> <certificat-pc>
<certificat-client> <clé-client> versions`. Aucun état de compte affiché par ces vérifications.
`outils/essai-collage-service.ps1` décrit le banc historique du service ; son adaptation au profil natif reste à valider.

## Commandes négociées du bureau

| Demande sans paramètre | Capacité | Effet |
|---|---|---|
| `session.terminer` | `fin_session` | Demande la fermeture de la session native et la restauration de l’écran. |
| `mise_a_jour.rechercher` | `maj_signee` | Vérifie le paquet de la source configurée hors diffusion. |
| `mise_a_jour.installer` | `maj_signee` | Demande l’activation du paquet en cache. Aucun chemin ou argument d’exécution ne vient du client. |

L’état `mise_a_jour` peut être absent ou nul. L’offre contient `version`, `nouvelle` ou null, `obligatoire`, `installation` et `erreur`. Une demande acceptée ne prouve pas l’activation. Vérifier la nouvelle version du service après reconnexion.

Le manifeste signé peut porter `version_minimale`, un triplet d’entiers au plus égal à la version proposée. Si la version installée est inférieure à ce seuil, bloquer les nouvelles diffusions et les changements de réglage. Garder la fin de session et le dépannage disponibles. Ne jamais interrompre un flux pour activer le paquet. Sans seuil, la mise à jour est facultative. Les clients historiques ne reçoivent pas implicitement les nouvelles capacités.
