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
| `reglages.ecrire` | `{"cle":"…","valeur":<booléen>}` | rien |
| `diagnostic.creer` | — | `{"chemin":"…"}` |
| `reparer` | — | rien ; remet pare-feu et dossier en état, relance moteur et pont |

- L'interface ouvre le lien d'accès partout **déjà publié** dans l'état : le pont en prépare un tout
  seul au démarrage, et `acces.connexion` en force un neuf qui rend l'ancien inutilisable. Elle
  n'envoie `acces.connexion` que s'il n'y a pas de lien, ou s'il a expiré.
- `association.demarrer` relance une association s'il y en a une : nouveau QR code et nouveau code.
  `code` : le code manuel (conception 4.2), à afficher tel quel à côté du QR code pour l'iPhone qui
  ne peut pas le lire. Même durée que le QR code, un seul usage ; annulé avec l'association après
  5 échanges sans succès (`association.etat` : `bloquee`). Échange : `docs/collage.md`. L'appareil
  associé est nommé « iPhone », « iPhone 2 »… dans le moteur (nom unique : il sert aussi de clé à
  son choix d'écran).
- `diagnostic.creer` : rapport texte dans `<dossier du service>\Diagnostics`, lisible par
  l'utilisateur de la console, les 5 plus récents gardés. Sans adresse, ni lien, ni compte, ni nom
  du PC ou de l'utilisateur, ni code, ni texte collé (`src/diagnostic.rs`).
- Réglages connus : `demarrage_avec_windows`, `mises_a_jour_auto`. Le service les garde ; leur effet
  appartient à l'interface (icône à l'ouverture de session) et aux mises à jour.
- Service d'essai seulement (`--essai`) : la réponse d'`association.demarrer` porte aussi
  `essai_code`, pour appairer le client d'essai, qui n'envoie pas le jeton du QR code.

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
  `bloquee` (code manuel annulé après 5 échanges sans succès : recommencer l'association).
- `appareils[].derniere_connexion` : début de la dernière session (secondes Unix), 0 si aucune.
- `ecran.modes` : `possible`, `aucun_ecran` ou `impossible` (conception, section 3.4). Relevés dans
  la session de la console au démarrage, à chaque changement de session, à chaque abonnement et
  après chaque session. Vide avant le premier relevé. `eteint`, `cote` et `meme` demandent
  l'écran virtuel ; `cote`, `meme` et `telquel`, un écran branché au PC.
