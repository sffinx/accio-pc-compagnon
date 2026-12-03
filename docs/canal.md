# Canal entre le service et l'interface

Contrat commun au service (`src/service.rs` et ses modules) et à l'interface (Slint). Version 1,
2026-12-03. Tout changement incompatible augmente `protocole`.

## Transport

- Canal nommé local `\\.\pipe\AccioPC.Interface`, en mode message, avec plusieurs clients possibles
  (fenêtre et icône de notification). Créé par le service. Connexions par le réseau refusées
  (`PIPE_REJECT_REMOTE_CLIENTS`).
- Droits : système et administrateurs, plus le compte de l'utilisateur ouvert à la console (son SID,
  lu sur le jeton de la session). Le canal est recréé à chaque changement de session. Aucun autre
  compte, aucun « Tout le monde ».
- Le service vérifie aussi le client à la connexion (`GetNamedPipeClientProcessId`, puis son
  jeton) : il doit appartenir à la session de la console.
- Messages : JSON en UTF-8, un objet par message, 64 Kio au plus.

## Échanges

Le service parle le premier :

```json
{"evenement":"bonjour","protocole":1,"version":"0.1.0"}
```

Demande de l'interface, toujours avec un `id` qu'elle choisit :

```json
{"id":7,"demande":"acces.connexion"}
```

Réponse du service, avec le même `id` :

```json
{"id":7,"ok":true,"donnees":{}}
{"id":7,"ok":false,"erreur":"texte court pour l'utilisateur"}
```

Les `erreur` sont des textes d'interface : courts, sans jargon ni nom technique (voir les règles
d'interface du `AGENTS.md`). Les événements du service n'ont pas d'`id`.

## Demandes

| Demande | Paramètres | Données de la réponse |
|---|---|---|
| `etat` | — | l'état complet (ci-dessous) |
| `abonner` | — | rien ; ensuite chaque changement arrive en événement `etat` |
| `acces.connexion` | — | rien ; le lien arrive dans l'état (`acces.lien`) |
| `acces.prolonger`, `acces.pause`, `acces.reprise`, `acces.deconnexion` | — | rien |
| `association.demarrer` | — | `{"qr_svg":"…","code":"ABCD-EFGH-JKLM","expire_a":<secondes Unix>}` |
| `association.annuler` | — | rien |
| `appareils.retirer` | `{"id":"<identifiant>"}` | rien |
| `reglages.ecrire` | `{"cle":"…","valeur":…}` | rien |
| `diagnostic.creer` | — | `{"chemin":"…"}` (rapport sans adresse, ni code, ni texte collé) |
| `reparer` | — | rien ; remet service, pare-feu et moteur en état |

L'interface ouvre le lien d'accès partout **déjà publié** dans l'état : le pont en prépare un tout
seul au démarrage, et `acces.connexion` en force un neuf qui rend l'ancien inutilisable. Elle
n'envoie `acces.connexion` que s'il n'y a pas de lien, ou s'il a expiré.

## État

```json
{
  "evenement": "etat",
  "pc": {"nom": "Bureau"},
  "moteur": {"etat": "pret"},
  "session": {"active": false, "appareil": null, "definition": null},
  "acces": {"etat": "actif", "lien": null, "compte": "…", "nom": "…", "expiration": 0,
            "relais": true, "erreur": null, "appareil_reste_liste": false},
  "ecran": {"modes": {"eteint": "possible", "cote": "possible", "meme": "impossible",
                      "telquel": "possible"}, "definition_pc": "2560 × 1440"},
  "appareils": [{"id": "…", "nom": "iPhone de …", "derniere_connexion": 0}],
  "association": {"etat": "aucune"},
  "reglages": {"demarrage_avec_windows": true, "mises_a_jour_auto": true}
}
```

- `moteur.etat` : `demarrage`, `pret`, `en_session`, `arrete`, `erreur`.
- `acces.etat` : celui du pont réseau (`demarrage`, `connexion-requise`, `approbation-requise`,
  `actif`, `pause`). `lien`, `compte` et `nom` ne vont **qu'au canal** : jamais dans un journal ni un
  rapport.
- `acces.appareil_reste_liste` : vrai après une déconnexion, tant que l'interface n'a pas dit à
  l'utilisateur que l'appareil reste dans la liste de son compte Tailscale.
- `association.etat` : `aucune`, `attente`, `appaire` (avec `appareil`), `expiree`, `refusee`.
- `ecran.modes` : `possible`, `aucun_ecran` ou `impossible` (voir la conception, section 3.4).
