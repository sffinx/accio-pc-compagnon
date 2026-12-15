# Canal à double certificat (PC ↔ appli Accio PC)

Contrat commun au compagnon PC (`src/collage.rs`, `src/code_manuel.rs`, `src/presse_papiers.rs`)
et à l'appli Accio PC. Version 1, 2026-12-03. Il remplace le script PowerShell du presse-papiers
(`MBCLIP1`, `MBCOPY1`, `MBSEQ1`, `MBDIAG1` inchangés : l'appli actuelle marche sans changement)
et l'étend par des messages versionnés et le code manuel d'association.

## Transport

- Découverte native : annonce mDNS `_punktfunk._udp` du moteur, autorisée en UDP 5353
  depuis le réseau local uniquement. Son port média vaut base + 9 ; l’application en déduit
  le port du canal (base − 3), même avant le premier appairage. L’annonce ne donne aucune
  confiance à un certificat : la preuve du code ou du QR code et l’épinglage restent obligatoires.
- TCP, port de base − 3 (base : port HTTP du moteur d'Accio PC, choisi par `src/ports.rs`,
  48989 par défaut, donc 48986). Le service écoute sur toutes les adresses ; le pare-feu
  (« Accio PC - collage (TCP) ») ne l'ouvre qu'au réseau local. Accès partout : le pont réseau
  relaie ce port, l'appli y vient par 127.0.0.1.
- Premier octet `0x16` : poignée de main TLS (ci-dessous). Sinon : refus, rien en clair.
- 16 connexions à la fois au plus ; les refus vont au journal une fois par minute au plus.

### TLS mutuel

- TLS 1.3 seul, échange de clés hybride post-quantique imposé (RFC 10024) : X25519MLKEM768 en
  premier, SecP256r1MLKEM768 accepté. rustls 0.23.48 et AWS-LC, fournisseur commun dans
  `securite/src/tls.rs`. Un client TLS 1.2, ou TLS 1.3 sans groupe hybride, est refusé sans repli :
  le journal note « client sans échange TLS 1.3 hybride post-quantique ». Le groupe négocié est
  vérifié encore après la poignée de main. Le client local du moteur (`src/moteur.rs`) suit la
  même règle. L'appli iPhone (OpenSSL 3.5) impose les mêmes groupes de son côté.
- Cette règle protège l'échange de clés. Les signatures RSA, ECDSA ou Ed25519 de la poignée de
  main restent classiques ; la preuve `ACCIOPQ1` et les preuves d'association (Argon2id,
  HMAC-SHA-256) couvrent un adversaire quantique actif.
- Tests : groupe négocié vérifié par une vraie connexion rustls, refus des clients classiques
  (P-256, X25519, P-384) avec la raison au journal, et interopérabilité OpenSSL 3.5+ via
  `ACCIO_TEST_OPENSSL` et le test spécialisé `canal_hybride_interopere_avec_openssl`. Le banc iOS
  vérifie les deux groupes hybrides, refuse les serveurs TLS 1.2 et 1.3 classiques et exécute le
  transport de production avec une identité cliente RSA 2048.
- Le PC présente **le certificat du moteur** : celui que l'appli a
  épinglé à l'appairage (et dont le QR code porte l'empreinte). Sa clé est chiffrée par DPAPI
  avec la clé de la machine (`cle.dpapi`, format historique) ;
  le compagnon la lit avec la même entropie (`src/identite.rs`).
- L'appli présente son certificat d'appairage. Le PC ne l'accepte que s'il est, octet pour octet,
  celui d'un appareil appairé au moteur et activé (`etat.json` du moteur, relu à chaque
  connexion). Signatures de la poignée de main vérifiées par rustls. Aucune reprise de session.
- Preuve hybride (`ACCIOPQ1`, `securite/src/preuve.rs`) : juste après la poignée de main,
  l'appli envoie `ACCIOPQ1 <octets>\n` puis sa preuve : longueur du certificat sur 2 octets,
  son certificat ML-DSA-87 (DER), puis sa signature ML-DSA-87 (4 627 octets) de
  `Accio PC - preuve hybride v1\0` || `A` || exportateur TLS (RFC 8446 §7.5, étiquette
  `EXPORTER-Accio-preuve-hybride-v1`, 32 octets, sans contexte). Le PC répond `ACCIOPQ1 <octets>\n`,
  un octet (0 : clé non retenue par le moteur, 1 : retenue à confirmer, 2 : confirmée), puis sa
  propre preuve, rôle `P`, avec l'identité ML-DSA-87 du moteur natif. La demande habituelle suit.
  L'exportateur dépend de toute la poignée de main : une preuve ne sert que pour sa connexion.
- Un appareil que le moteur a fait passer à ML-DSA-87 (`key_algorithm` `mldsa87`) garde sa clé
  classique pour le canal, qui exige alors sa preuve avec la clé confirmée : sans elle, ou avec
  une autre clé, la connexion est refusée et le journal le dit. Un appareil sans clé ML-DSA-87
  retenue passe encore sans préambule (transition, anciennes applis). Coût : environ 12 Ko et
  une signature ML-DSA-87 par sens et par connexion, et un aller-retour de plus.
- Appareil retiré du moteur : refusé à la connexion suivante ; une connexion `ACCIO1` ouverte se
  ferme dans les 5 s.
- Une demande entière (anciens messages) : 10 s au plus. Écriture : 5 s au plus.

## Anciens messages (une demande par connexion)

Le serveur accepte 16 connexions simultanées, poignée de main comprise. Chaque écriture TLS dispose de 5 s. La poignée de main TLS et la demande historique doivent tenir ensemble dans 10 s. En ACCIO1, chaque message JSON est limité à 64 Kio et à 10 s de lecture. Une session silencieuse se ferme après 30 s. Le verrouillage interrompt toute copie ou tout collage en cours. Un déverrouillage ultérieur exige une nouvelle demande. Le code manuel passe par le canal TLS (`ACCIOCODE2`, ci-dessous) : 5 preuves fausses au plus, 30 s par lecture.

Entête : une ligne ASCII terminée par `\n`, 32 octets au plus. Taille : 4 Mio au plus. Une
demande inconnue ou refusée ferme la connexion sans réponse.

| Demande | Réponse |
|---|---|
| `MBCLIP1 <octets>\n` + texte UTF-8 | `OK\n` : texte mis dans le presse-papiers de Windows, fins de ligne en CRLF |
| `MBCOPY1\n` | `MBTEXT <octets>\n` + texte du presse-papiers en UTF-8, fins de ligne en LF (vide s'il n'y a pas de texte) |
| `MBSEQ1\n` | `MBSEQ <n>\n` : compteur de modifications du presse-papiers |
| `MBQUIT1\n` | `OK\n` après fermeture native et restauration ; `ERREUR\n` si incomplète ; `HISTORIQUE\n` si le compagnon utilise le moteur historique |
| `MBDIAG1 <octets>\n` + rapport JSON | `OK\n` ; le PC enregistre le rapport complété par le sien (`Diagnostics\appli-<date>.json`, lisible par l'utilisateur de la console, 5 gardés) |

Le presse-papiers est celui de la session ouverte à la console : le service (session 0) passe par
un processus d'aide qu'il lance dans cette session (`accio-pc presse-papiers`).

La fermeture relit l’autorisation de l’appareil juste avant l’action. Le contrôle natif ferme le
flux, puis le compagnon attend la libération du verrou de capture avant de restaurer l’écran.
Le client conserve sa session après une coupure de transport ; seule une fermeture explicite
demande cette restauration. Une erreur native ne déclenche pas une commande historique.

Journal : nom de l'appareil dans le moteur et nombre de caractères seulement. Jamais de texte
collé ni d'adresse.

## Messages versionnés (`ACCIO1`)

Après la poignée de main, l'appli envoie `ACCIO1\n`, puis un objet JSON par ligne (UTF-8, `\n`,
64 Kio au plus). La connexion reste ouverte. Chaque message a un `type`.

### Ouverture

L'appli envoie d'abord :

```json
{"type": "bonjour", "protocole": 1, "appli": "0.13.0"}
```

Le PC répond :

```json
{"type": "bonjour", "protocole": 1, "pc": "0.1.0", "appareil": "iPhone"}
```

- `protocole` : le plus petit des deux. Une appli plus récente parle alors la version du PC (et
  peut proposer de mettre à jour Accio PC sur le PC).
- Appli trop ancienne pour ce PC (`protocole` < 1) : `{"type": "mise_a_jour", "qui": "appli"}`,
  puis fermeture.
- Premier message autre que `bonjour` : `{"type": "erreur", "erreur": "bonjour_attendu"}`, puis
  fermeture.
- `appareil` : le nom de l'appareil dans le moteur (celui des choix d'écran).

Puis le PC envoie `pc.etat` et `ecran.modes`, et les renvoie **à chaque changement**.

### PC → appli

`pc.etat` : ce qui est synchronisé (conception, section 5). Ni lien, ni compte, ni nom du PC dans
le réseau.

```json
{"type": "pc.etat", "version": 1796313600123, "nom": "BUREAU",
 "moteur": "pret", "session": {"active": false, "appareil": null, "definition": null},
 "acces": {"etat": "actif", "expiration": 1811865600},
 "appareils": [{"nom": "iPhone", "derniere_connexion": 1796313000}]}
```

- `moteur` : `demarrage`, `pret`, `en_session`, `arrete`, `erreur`.
- `acces.etat` : celui du canal de l'interface (`docs/canal.md`) ; `expiration` : secondes Unix,
  0 si inconnue.

`ecran.modes` : ce que l'écran du PC permet, et le mode gardé pour cet appareil.

```json
{"type": "ecran.modes", "version": 1796313600124,
 "modes": {"eteint": "ok", "cote": "ok", "meme": "ok", "telquel": "ok"},
 "largeur": 2560, "hauteur": 1440, "choix": "cote"}
```

- `modes` : `ok`, `aucun_ecran` ou `impossible` par mode ; `{}` tant que l'écran n'a pas été
  relevé (le PC le relève à chaque ouverture). Même forme que les modes que l'appli garde
  aujourd'hui.
- `largeur`, `hauteur` : définition de l'écran du PC, `null` si inconnue.
- `choix` : mode gardé pour cet appareil, `null` s'il n'en a pas choisi (Éteint s'applique).
  L'appli qui a un choix enregistré et voit `null` l'envoie.

`pc.evenement` : `{"type": "pc.evenement", "evenement": "veille"}`. Valeurs : `veille`,
`verrouillage`, `deverrouillage`, `arret` (arrêt du service, donc de Windows ou d'Accio PC).

`version` : numéro croissant pour tout le PC, au moins l'heure en millisecondes (il croît aussi
d'un démarrage du service à l'autre). L'appli ignore un `pc.etat` ou un `ecran.modes` d'une
version plus petite que le dernier reçu (connexions qui se chevauchent).

### Appli → PC

`ecran.choix` : le mode de l'écran du PC pendant les sessions de cet appareil (conception 3.4).

L’appli peut joindre `"taille":[largeur,hauteur]` en pixels. Le PC confirme la taille de la prochaine session dans le même champ si le mode est accepté. Les anciens clients conservent leur enveloppe. Si un ancien PC omet le champ, l’appli conserve sa demande initiale.

Par défaut la taille est inchangée. « Comme l’écran du PC » utilise les proportions du moniteur physique dans les limites proposées par l’appareil. Les plafonds 1080p, 1440p et 4K limitent les deux côtés, y compris en portrait. Aucun agrandissement. Le cadrage et les quatre modes restent séparés de cette négociation. Une taille invalide ou un écran physique demandé mais absent déclenche respectivement `taille_invalide` ou `taille_pc_absente` avant tout enregistrement de mode.

```json
{"type": "ecran.choix", "id": 1, "mode": "cote", "version": 1796313600500}
```

- `version` : choisie par l'appli, croissante (l'heure en millisecondes convient). Le PC garde le
  choix si `version` n'est pas plus petite que celle du dernier choix accepté de cet appareil
  (« la dernière écriture du propriétaire gagne », conception 5).
- Réponse :

```json
{"type": "ecran.choix", "id": 1, "choix": "cote", "mode": "eteint", "raison": "aucun_ecran",
 "version": 1796313600500}
```

- `choix` : le mode gardé ; `mode` : celui qui sera appliqué au début de la prochaine session ;
  `raison` : pourquoi il diffère (`aucun_ecran`, `impossible`), `null` sinon.
- Choix plus ancien que le dernier accepté : non gardé, réponse avec le choix en place, sa
  version et `"ignore": true`.
- Un `ecran.modes` suit, avec le nouveau `choix`.

`ping` : `{"type": "ping", "id": 2}` → `{"type": "pong", "id": 2}`. L'appli en envoie un toutes
les 5 s. Le PC ferme la connexion après 30 s sans message.

Erreurs : `{"type": "erreur", "id": <id ou null>, "erreur": "<code>"}` ; codes `illisible`
(pas du JSON, champ manquant ou invalide), `inconnu` (type inconnu), `indisponible` (choix non
gardé).

### États fantômes

L'appli ne montre l'état du PC que si elle a reçu un message de cette connexion depuis moins de
12 s (pong compris) ; sinon « Recherche ». Le PC prévient avant la veille, au verrouillage et à
l'arrêt.

## Code manuel d'association

Pour l'iPhone qui ne peut pas lire le QR code (conception 4.2). L'interface affiche un code de
12 caractères à côté du QR code, groupé par 4 : `ABCD-EFGH-JKLM`. Il ne sert que pendant une
association en cours : il donne à l'appli ce que porte le QR code.

- Alphabet : `ABCDEFGHJKLMNPQRSTUVWXYZ23456789` (ni 0, ni O, ni 1, ni I) : 60 bits.
- Saisie : l'appli met en majuscules, retire espaces et tirets, refuse tout autre caractère et
  toute longueur autre que 12. Le mot de passe est ces 12 caractères ASCII.
- Même cycle que le QR code : 5 minutes, un seul usage. Après 5 preuves fausses, le code et
  l'association sont annulés (`association.etat` : `bloquee`).
- Clé du code : `Kc = Argon2id(code, sel = "Accio PC association 3\0" ‖ sel du code)`, mêmes
  paramètres que l'association v3 ; le sel du code, 16 octets aléatoires, est tiré avec le code.
- Aucun échange en clair, aucune primitive en plus de l'association v3 : SPAKE2 est retiré.

### Échange (`ACCIOCODE2`)

Sur le canal, en TLS 1.3 à échange hybride, avec le certificat d'appareil de l'appli, encore
inconnu : pendant une association, le PC le laisse entrer comme pour la preuve v3. L'appli ne
connaît pas encore le certificat du PC : elle l'accepte tel quel (signature de la poignée de
main vérifiée) et ne lui fait confiance qu'après sa preuve du code. Préambule `ACCIOPQ1` exigé
des deux côtés ; l'appli n'en garde rien si l'échange échoue.

1. Appli : `ACCIOCODE2\n`.
2. PC : `ACCIOCODE2 <sel, 32 chiffres hexadécimaux>\n`, ou `ACCIOCODE2 aucun\n` (aucun code en
   cours, déjà utilisé ou annulé).
3. Appli : `ACCIOCODE2 <preuve A>\n`, `HMAC-SHA-256(Kc, "Accio PC association 3 preuve\0" ‖ A ‖
   exportateur)`, exportateur TLS de la connexion, étiquette `EXPORTER-Accio-code-v2`, 32 octets,
   sans contexte ; 64 chiffres hexadécimaux.
4. PC, preuve fausse : `ACCIOCODE2 faux <restants>\n`, ou `ACCIOCODE2 annule\n` à la 5e. Preuve
   juste : `ACCIOCODE2 <preuve P>\n` (rôle `P`), puis une ligne JSON, ce que porte le QR code :

```json
{"secret": "ABCDEFGHIJKLMNOP", "empreinte": "<SHA-256 du certificat du moteur, 64 hexa>",
 "port": 48989, "nom": "BUREAU", "moteur": "natif"}
```

5. L'appli vérifie la preuve du PC (fausse : ce n'est pas le bon PC, ne rien garder). La suite
   est celle du QR code (association v3 ci-dessous), avec `secret` et `empreinte` (complète ici,
   pas seulement les 128 premiers bits).

Toute erreur de format : `ACCIOCODE2 refus\n`, puis fermeture. Délais : 30 s par lecture
(Argon2id : 0,16 s mesurées sur un processeur de serveur ; pas encore mesuré sur téléphone).

Sécurité : un faux PC, ou un intermédiaire, ne prouve rien sans le code. La preuve A qu'il
recueille ne se vérifie hors ligne qu'en essayant les 2^60 codes, chacun par Argon2id à 64 Mio :
hors de portée pendant les 5 minutes de l'association. Un ordinateur quantique n'y gagne qu'une
recherche de Grover, soit environ 2^30 Argon2id à la suite, hors de portée aussi. En ligne, un
attaquant n'a que 5 essais sur 2^60. Le journal note l'issue (« code manuel prouvé », « faux, n
essais restants », « annulé »), jamais le code ni le contenu.

## Clé de propriétaire (`ACCIOPROP1`)

Retrouver ses PC sur un nouveau téléphone, sans QR code, et retirer un téléphone perdu
(`securite/src/proprietaire.rs`). Chaque téléphone garde ses propres identités ; le propriétaire
a en plus une clé ML-DSA-87 commune à ses téléphones (Trousseau iCloud, ou phrase de 12 mots).
Le PC ne garde que la clé publique, son attestation, la liste des appareils de ce propriétaire et
celle des appareils retirés (`<racine>\proprietaires.json`, dossier du service ; un fichier
illisible n'est jamais écrasé).

- Clé : `graine = HKDF-SHA-256(sel "Accio PC proprietaire v1", entropie de 16 octets, info
  "ML-DSA-87 graine", 32 octets)`, puis ML-DSA-87 `KeyGen_internal(graine)` ; identifiant :
  SHA-256 de la clé publique brute (2 592 octets). Phrase : BIP-39 de l'entropie, liste française.
- Signatures (ML-DSA-87 pur, 4 627 octets) de `"Accio PC proprietaire v1\0" ‖ acte ‖ a ‖ b` :
  `P` attestation (empreinte du certificat ML-DSA-87 du PC, empreinte du certificat du moteur),
  `A` admission (exportateur, empreinte du certificat du téléphone), `X` retrait (exportateur,
  empreinte de l'appareil retiré), `R` remplacement (exportateur, identifiant de la nouvelle
  clé). Exportateur TLS : étiquette `EXPORTER-Accio-proprietaire-v1`, 32 octets, sans contexte.

Sur le canal, préambule `ACCIOPQ1` exigé, une demande par connexion, `ACCIOPROP1 refus\n` pour
tout refus (journal : « clé de propriétaire : … »). Identifiants et empreintes en 64 chiffres
hexadécimaux.

| Demande | Qui | Réponse |
|---|---|---|
| `ACCIOPROP1 enregistrer 7219\n` + clé publique + attestation | appareil appairé | `ACCIOPROP1 ok\n` : clé gardée, cet appareil lié à elle |
| `ACCIOPROP1 attestation <id>\n` | tout appareil | `ACCIOPROP1 attestation 4627\n` + attestation + `{"nom": …, "empreinte": "<moteur>"}\n`, ou `ACCIOPROP1 inconnu\n` |
| `ACCIOPROP1 admettre <id> 4627\n` + signature `A` | téléphone inconnu | `ACCIOPROP1 ok\n` après approbation de sa demande d'accès ; `ACCIOPROP1 retire\n` si ce téléphone a été retiré de ce PC |
| `ACCIOPROP1 appareils <id>\n` | appareil de ce propriétaire | `ACCIOPROP1 appareils <octets>\n` + `[{"id", "nom", "derniere_connexion", "moi"}]` |
| `ACCIOPROP1 retirer <id> <cible> 4627\n` + signature `X` | appareil appairé | `ACCIOPROP1 ok\n` : cible retirée du moteur, ses sessions coupées ; `ACCIOPROP1 inconnu\n` : cible jamais vue ici, notée comme retirée quand même |
| `ACCIOPROP1 remplacer <id> 11846\n` + nouvelle clé + son attestation + signature `R` de l'ancienne | appareil appairé | `ACCIOPROP1 ok\n` : mêmes appareils, ancienne clé oubliée |

Retrouver un PC (nouveau téléphone) :

1. Le téléphone ouvre le canal de chaque PC candidat (réseau local, Tailscale) avec son
   certificat d'appareil, encore inconnu : tant qu'une clé de propriétaire est connue, le PC le
   laisse entrer pour ces seules demandes. Préambule : le PC prouve son identité ML-DSA-87.
2. `attestation` : le téléphone vérifie, avec la clé publique tirée de la phrase ou du
   Trousseau, que l'attestation couvre l'identité ML-DSA-87 prouvée sur cette connexion et
   l'empreinte du moteur annoncée. Un autre PC ne peut pas la reprendre.
3. Il demande l'accès au moteur sous le nom `base32(SHA-256("Accio PC proprietaire v1 nom\0" ‖
   empreinte de son certificat))[:16]`, puis `admettre` sur le canal pendant cette demande. Le
   PC approuve la demande de ce nom **et** de ce certificat (8 s d'attente au plus), comme pour
   l'association v3, et lie l'appareil à la clé.

Retirer un téléphone perdu : `retirer` depuis un autre téléphone du propriétaire, puis
`remplacer` sur chaque PC (nouvelle clé, nouvelle phrase). Un appareil retiré perd l'accès tout de
suite, même en pleine session. Le retrait depuis l'interface du PC oublie aussi l'appareil dans
la liste du propriétaire.

Un appareil retiré reste noté par le PC, même s'il n'y était jamais venu : la clé de propriétaire
ne l'y admet jamais, même s'il la détient encore (Trousseau iCloud d'un téléphone perdu). Seule
une association depuis le PC (QR code ou code manuel) le fait revenir ; son `enregistrer`
suivant l'efface de cette liste. L'appareil d'un autre propriétaire, ou appairé sans clé, n'est
jamais touché par `retirer`. La liste garde les 1 024 derniers retraits.

Coût : un appareil inconnu obtient une poignée de main TLS hybride et une signature ML-DSA-87
du PC par connexion (16 connexions à la fois au plus), puis seulement ces demandes. Sans clé
de propriétaire, rien ne change : l'inconnu est refusé à la poignée de main.

## Essais

- Unitaires (`cargo test`) : faux client TLS avec certificats générés, anciens messages, refus
  (certificat inconnu, retiré, absent, faux PC), messages versionnés, version en retard, arrêt,
  code manuel en TLS hybride (sans association, sans code, sans préambule, bon, faux, 5 échecs,
  rien au journal), association v3, clé de propriétaire (enregistrement, attestation, admission,
  liste, retrait, remplacement et leurs refus).
- Le banc local dépendant de l’ancien protocole a été retiré ; refaire la validation native sans élévation avant de la déclarer acquise.
- Client d'essai en ligne de commande : `accio-pc essai-collage` (`src/collage.rs`, `essai`).
- Banc historique du service, à adapter et revalider avec le profil natif : `outils/essai-collage-service.ps1`, élevé, sans installation de pilote.
  Un certificat synthétique est admis dans l'état du moteur d'essai isolé. Vérifie la migration
  d'une ancienne clé, le certificat inchangé, la session 0 du service, l'aide du presse-papiers
  dans la session utilisateur, copie et collage TLS mutuels, `ACCIO1`, puis le nettoyage.
  Le service pose la règle TCP base moins 3, limitée au réseau local, et la retire à son arrêt.
  Le nom inclut le port ; seul le programme concerné est visé, sans retirer les autres règles.
  Vérifié le 3 décembre 2026 : 11 contrôles réussis, zéro échec. La véritable appli iPhone et
  l'avis de veille moderne restent à essayer sur ces appareils.

## Négociation des capacités

Depuis le 4 décembre 2026 : `protocole_min` et `capacites` optionnels dans le bonjour ACCIO1.
La version commune et l'intersection des capacités sont renvoyées avant tout état ; seuls les
événements négociés sont envoyés. `ecran.choix` sans `ecran_modes` reçoit `capacite_absente`,
sans modifier le choix. Un minimum plus récent que le PC reçoit `mise_a_jour` pour `pc` puis la
connexion se ferme. Ancien bonjour : réponse et comportement v1 inchangés.
Contrat complet, catalogue, exemples et coexistence avec le tube : `docs/canal.md`.
Code partagé indépendant : `protocole/`, dépendances Serde et serde_json seulement.

## Canal du moteur natif

La reprise locale des associations est implémentée dans `moteur::migration_native`.
Le service de migration doit arrêter les moteurs et fournir les octets du registre
historique depuis son dossier de confiance. `initialiser` crée uniquement un nouveau
dossier natif protégé, puis publie atomiquement le registre et son reçu : nom exact,
SHA-256 du certificat, droits complets versionnés pour les appareils activés,
correspondance des UUID et empreinte du registre source. Les appareils désactivés ne
figurent pas dans la liste native. Le registre historique reste intact.

Un dossier déjà présent est toujours refusé, même si sa liste a été vidée ou supprimée :
réexécuter la migration ne doit jamais annuler une révocation. Champs inconnus, état
d’activation ambigu, certificat invalide, doublon d’identité ou nom nécessitant une
transformation provoquent un refus explicite. Aucun nom n’est tronqué ou renommé.
Le format antérieur à `named_devices` doit être converti avant cette opération.
Le reçu et les registres restent locaux et ne doivent pas apparaître dans les diagnostics publics.

Essais : validation du format, publication sans remplacement, stockage protégé,
absence de réimport après révocation. Un test explicite lance le vrai moteur avec
des certificats synthétiques et un dossier neuf, vérifie les autorisations après
redémarrage, révoque un appareil et vérifie le refus après un second redémarrage.
Il n’ouvre aucun flux et n’installe aucun périphérique. Le parcours du service
installé doit encore appeler cette migration avant sa bascule ; ce test ne valide
pas à lui seul une connexion iPhone ni une mise à jour complète.

La cible de capture est relue après la préparation de chaque session par
`session-ecran cible <mode-appliqué>` : JSON `{"moniteur":"…"}` provenant de la
disposition CCD active. Aucun numéro `DISPLAYn` n’est conservé entre sessions.
« Tel quel » sélectionne le principal ; « Éteint » et « Côte à côte » exigent
l’adaptateur AccioVDD actif ; « Même image » exige une seule source partagée et
renvoie cette source, qui peut appartenir à la carte physique. Une disposition
incohérente est refusée. Cette commande est en lecture seule et ne prépare pas
l’écran à la place du parcours de session.

Le superviseur peut ensuite publier le contrôle épinglé par
`Coeur::moteur_natif_lance`. La liste et `appareils.retirer` gardent le contrat JSON
de l’interface ; l’identifiant opaque d’un appareil natif est son empreinte stable,
et son nom conserve les choix d’écran existants. La révocation passe par l’API native
et la liste est relue. Les réponses d’un lancement annulé ne peuvent pas rétablir
l’état prêt après l’arrêt. Cette sélection est explicite et ne déclenche aucun repli
vers le moteur historique. Le superviseur installé et la nouvelle association
doivent encore être raccordés avant la bascule du produit.

`HoteService::nouveau_natif` sélectionne explicitement l’identité native DPAPI et le
contrôle administratif HTTPS épinglé. Les messages du canal restent identiques. La
présence d’un fichier natif sur disque ne provoque aucune bascule. Le certificat du
conteneur doit être celui du moteur épinglé ; un remplacement ne change jamais cette
confiance. La migration des profils existants doit préserver leur épinglage.

À chaque contrôle TLS, puis toutes les cinq secondes sur ACCIO1, le compagnon relit
les autorisations du moteur. Seuls les appareils avec tous les droits natifs connus
(`0x1ff`), non expirés, accèdent à ce canal qui donne tous les contrôles Accio. Une
autorisation partielle n’est pas élargie. Les champs administratifs `credential` et
`next_credential` sont les empreintes des certificats actuels et en cours de rotation.
Le `fingerprint` stable du dossier ne suffit plus après rotation. Un moteur sans ces
champs est refusé pour l’authentification, sans repli sur la liste historique.

Essai Windows `canal_natif_dpapi_tls_mutuel_et_revocation` : conteneur synthétique,
TLS mutuel sur boucle locale, bonjour, état et ping, révocation, puis remplacement
du certificat refusé. Aucun magasin Windows ni pilote touché. La sélection native
par le service de production et le parcours de session iOS restent à raccorder.

Le constructeur natif reçoit aussi le port QUIC explicite, non nul. Il ajoute au
message `pc.etat` le champ `diffusion: {moteur: "natif", protocole: 1, port: …,
empreinte: …}`. L’empreinte est le SHA-256 du certificat natif, en 64 caractères
hexadécimaux. Elle vient du contrôle administratif local épinglé, pas du réseau.
Ce message ne circule qu’après TLS mutuel et négociation. Le client garde le
certificat du canal et utilise cette empreinte uniquement pour le transport natif.
Les profils historiques sans moteur natif n’annoncent pas ce champ.

`conserver_identite_historique` permet au constructeur natif de présenter le
certificat Accio déjà connu des téléphones. Le dossier et son empreinte attendue
sont explicitement fournis par la migration locale ; aucun fichier présent ne
déclenche ce choix. Une identité différente est refusée dès la construction et
à la relecture. L’autorisation des téléphones et la révocation continuent à venir
du moteur natif. Son registre doit donc avoir reçu les appareils conservés avant
la bascule ; le service effectue ce transfert une seule fois.

Le test Windows à deux identités distinctes vérifie TLS mutuel avec l’ancien
certificat, annonce du nouveau, révocation, puis remplacement du certificat
historique refusé. Il ne modifie aucun magasin de certificats Windows.

Le service accepte un profil natif explicite `--natif <dossier>`.
Il initialise le registre une seule fois, relève la cible
actuelle dans la console, lance le moteur sous SYSTEM dans cette session et attend
son contrôle HTTPS épinglé. Le canal conserve le certificat historique lorsqu'un
profil est migré ; les autorisations sont relues auprès du moteur natif. Aucun
réimport après révocation. Les variables de configuration natives héritées du
compte du service sont écartées, y compris les jetons et options d'association.

Le banc en VM du 7 décembre a validé deux démarrages du véritable service, l'état
prêt, l'identité stable et l'arrêt sans processus orphelin, avec le moteur Release
issu de GitHub. Secure Boot, HVCI, Defender et SAC en évaluation sont restés actifs.
Ce banc ne valide pas à lui seul un flux ni le cycle des modes d’écran. Le manifeste
signé sélectionne maintenant explicitement le paquet natif avec `moteur_natif`.

## Première association native (v3)

QR code `ACCIO:3:<secret>:<empreinte>:<adresse>[:<port>]` (`src/association.rs`) : `secret`,
80 bits aléatoires en base 32 (16 caractères) ; `empreinte`, 128 premiers bits du SHA-256 du
certificat du moteur, base 32 ; `adresse`, IPv4 en hexadécimal ; `port`, seulement s'il diffère
de 48989. Plus de code à 4 chiffres. Le code manuel donne le même `secret` après sa preuve.

Le secret ne circule jamais. Les deux côtés tirent de son texte la clé d'association
(`securite/src/association.rs`) :

- `K = Argon2id(secret, sel = "Accio PC association 3\0" ‖ 16 premiers octets de l'empreinte)`,
  RFC 9106, version 0x13, 64 Mio, 3 passes, 4 voies, 32 octets ;
- nom de la demande d'appairage : base 32 des 10 premiers octets de
  `HMAC-SHA-256(K, "Accio PC association 3 nom")` (16 caractères) ;
- preuve du rôle `A` (appli) ou `P` (PC) : `HMAC-SHA-256(K, "Accio PC association 3 preuve\0" ‖
  rôle ‖ exportateur)`, exportateur TLS de la connexion du canal (étiquette
  `EXPORTER-Accio-association-v3`, 32 octets, sans contexte).

Déroulé :

1. L’application sonde le certificat QUIC du moteur, vérifie les 128 bits du QR ou les 256 bits
   reçus du code manuel, puis envoie sa demande d’accès sous le nom tiré de `K`. Cette demande prouve la
   clé du téléphone et ne démarre aucun flux. Elle attend l’approbation (15 s au plus).
2. Pendant ce temps, l’application ouvre le canal (TLS 1.3 hybride, certificat du moteur
   vérifié par son SHA-256 complet, SNI de l’identité native) avec son certificat d’appareil,
   encore inconnu du moteur. Pendant une association, et seulement pendant elle, le PC laisse
   entrer ce certificat pour une seule chose : préambule `ACCIOPQ1` exigé, puis
   `ACCIOASSOC3 <preuve A en 64 chiffres hexadécimaux>\n`. Toute autre demande reçoit
   `ACCIOASSOC3 refus\n`.
3. Preuve fausse : `ACCIOASSOC3 refus\n`, comptée ; au 5e échec l’association s’arrête
   (`bloquee`). Preuve juste : le PC cherche jusqu’à 8 s la demande d’appairage au nom attendu
   **et** à l’empreinte du certificat de cette connexion, locale, directe, unique. Une autre
   demande au même nom (le nom a pu être observé) arrête tout. Il l’approuve (tous les droits,
   sans échéance ; empreinte et nom revérifiés par le moteur), puis répond
   `ACCIOASSOC3 <preuve P>\n`.
4. L’application vérifie la preuve du PC. Fausse ou absente : le PC n’est pas gardé, sa clé
   ML-DSA-87 retenue au préambule est oubliée. Juste : elle garde le PC, sa clé ML-DSA-87 et le
   certificat du canal, puis attend les métadonnées authentifiées du canal comme avant.

Réassociation d’un téléphone déjà appairé (l’application a oublié ce PC, l’identité du
téléphone reste la même) : le moteur accorde sa demande d’accès sans attente. Pendant une
association, le canal exige le préambule `ACCIOPQ1` de tout appareil, appairé ou non ; un
appareil déjà pleinement autorisé qui prouve l’association la termine sous son nom (`appaire`),
sans approbation au moteur, et reçoit la preuve du PC. Ses demandes ordinaires restent servies.

Un intermédiaire capable de se faire passer pour le moteur (clé classique cassée) voit au plus
le nom de la demande. Il ne sait produire aucune preuve : `K` exige le secret, et chaque preuve
ne vaut que pour sa connexion. Le PC n’approuve donc jamais son certificat, et l’application
refuse un PC qui ne prouve pas. Tout est symétrique (Argon2id, HMAC-SHA-256) : un ordinateur
quantique n’y gagne qu’une recherche de Grover sur 80 bits d’Argon2id, hors de portée en
5 minutes. L’annulation et l’approbation sont sérialisées.

Sur un PC migré, le canal conserve le certificat historique par défaut. Le SNI
`accio.<32 premiers chiffres hexadécimaux du SHA-256>.<32 suivants>` sélectionne
l’identité native. Ce nom n’accorde aucune confiance : chaque client vérifie son
certificat épinglé, et le serveur exige toujours un téléphone autorisé.
L’application récupère le certificat complet en vérifiant son SHA-256, puis attend
les métadonnées authentifiées du canal Accio avant de terminer l’association.

Le banc réel `association_native_par_code_manuel_et_annulation` vérifie le code
manuel, le refus d’un mauvais nom de demande, l’annulation, la preuve d’association sur le
canal pendant la demande QUIC, l’approbation, le canal TLS et la révocation persistante après
relance. Il n’est pas lancé par la compilation GitHub. Ce banc ne lance aucun flux et n’installe
aucun pilote. Les essais physiques iPhone et les performances restent distincts.
Le lanceur fournit une clé RSA 2048 éphémère au format PKCS#8 PEM dans
`ACCIO_NATIVE_PAIRING_RSA_KEY`, sous des permissions administrateur/SYSTEM,
puis la supprime. Le banc utilise ainsi le même algorithme que l’identité iOS,
y compris pour la première demande QUIC, et ne lit aucune clé de téléphone.
