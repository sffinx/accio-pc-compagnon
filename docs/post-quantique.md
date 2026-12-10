# Accio PC post-quantique

État au 10 décembre 2026, pour le compagnon (ce dépôt) et l'appli iPhone (`accio-pc-ios`).
Seules des primitives normalisées et auditées servent : FIPS 203 (ML-KEM), FIPS 204 (ML-DSA),
RFC 10024 (échanges TLS hybrides), RFC 8446 (TLS 1.3 et son exportateur), RFC 2104 (HMAC),
RFC 9106 (Argon2id), RFC 5869 (HKDF), BIP-39 (encodage de la phrase, licence MIT). Aucune
construction expérimentale.

## Ce qui est protégé

| Lien | Échange de clés | Authentification | Repli classique |
| --- | --- | --- | --- |
| Mises à jour du compagnon | sans objet | Ed25519 **et** ML-DSA-87 (`manifeste.sig`, 4 691 octets) | aucun : les deux signatures sont exigées |
| Canal du compagnon (port HTTP moins 3) | TLS 1.3, X25519MLKEM768 ou SecP256r1MLKEM768 seuls | certificats classiques épinglés + preuve ML-DSA-87 sur l'exportateur TLS, dans les deux sens (`ACCIOPQ1`, [collage.md](collage.md)) | aucun : un pair classique est refusé et noté |
| Contrôle local du moteur | TLS 1.3 hybride seul | certificat épinglé | aucun |
| Session Punktfunk (image, son, entrées) | QUIC, SecP384r1MLKEM1024, X25519MLKEM768 ou SecP256r1MLKEM768 seuls (`kx.rs` du correctif) | bascule ML-DSA-87 de Punktfunk, liée à la preuve du canal | un seul nouvel essai classique, prévu par Punktfunk tant que l'empreinte ML-DSA-87 est en attente ; jamais une fois confirmée ; noté au diagnostic |
| Réseau Tailscale (pont Go, 1.106.4 des deux côtés) | WireGuard hybride X25519 + ML-KEM-768 entre pairs 1.106.3 ou plus | clés de nœud classiques | décidé par Tailscale (voir les limites) ; l'appli signale une liaison classique |

Les clés d'appareil se créent seules et ne sont jamais montrées : sur l'iPhone, l'identité
ML-DSA-87 vient du moteur natif (aws-lc) et reste dans le trousseau, sur cet appareil seulement ;
sur le PC, l'hôte embarqué la garde dans son conteneur DPAPI, à côté de l'identité P-256.

## Limites externes

Vérifiées en ligne le 10 décembre 2026.

- **Tailscale** : seul le tunnel WireGuard entre pairs devient hybride, et seulement si les deux
  pairs ont 1.106.3 ou plus. Le serveur de coordination, les clés de nœud, l'authentification et
  Tailnet Lock restent classiques. Accio ne choisit pas ce comportement : l'appli lit le
  protocole de chaque pair (`wg-v1-ts-pqh-v1` ou `wg-v1`) et signale une liaison classique.
- **Certificats TLS** : ML-DSA dans les certificats TLS et les signatures composites restent des
  brouillons de l'IETF. Le canal garde des certificats classiques pour la poignée de main et
  ajoute la preuve ML-DSA-87 liée à l'exportateur.
- **PAKE post-quantique** : aucun n'est normalisé (draft-vos-cfrg-pqpake-04 est un brouillon
  individuel). Voir l'étude ci-dessous.
- **Apple** : le guide de sécurité d'Apple annonce ML-KEM et ML-DSA pour iMessage, TLS,
  le VPN et CryptoKit. Il n'annonce rien pour le Trousseau iCloud ni la sauvegarde iCloud. Accio
  n'y synchronise que l'entropie de la clé de propriétaire (décision du 10 décembre : Trousseau
  par défaut). Sa protection en transit et chez Apple dépend donc d'Apple, et rien ne la dit
  post-quantique. La phrase de 12 mots, sur papier, évite cette dépendance. Les identités de
  chaque téléphone ne quittent jamais l'appareil. La signature des applis (SideStore) et le
  magasin de certificats d'iOS restent classiques et hors de notre portée.
- **Téléphone perdu et iCloud** : tant que le téléphone perdu reste dans le compte Apple, le
  Trousseau peut lui synchroniser la clé de propriétaire, même remplacée. Chaque PC joint au
  moment du retrait le note comme retiré et ne l'admet plus jamais avec cette clé : son identité
  d'appareil n'est jamais synchronisée, donc elle le désigne toujours. Un PC éteint à ce moment
  l'apprend à sa prochaine réponse au téléphone qui a fait le retrait. Il faut quand même effacer
  le téléphone ou le retirer du compte Apple (Localiser) ; l'appli le dit au moment du retrait.
- **Synchronisation iCloud** : le Trousseau ne synchronise un élément qu'entre applis du même
  groupe d'accès (équipe de signature et identifiant d'appli). Avec SideStore, les deux
  téléphones doivent donc être signés par le même compte. Non vérifié sur deux téléphones réels.
- **Recherche des PC** : un nouveau téléphone cherche les PC sur son réseau Wi-Fi (annonces du
  réseau local). Retrouver un PC seulement joignable par Tailscale reste à faire.
- **Retrait d'un appareil** : un PC éteint au moment du retrait le reçoit à sa prochaine réponse au
  téléphone qui a fait le retrait. D'ici là, l'appareil retiré garde l'accès à ce PC.
- **Phrase de 12 mots** : 128 bits d'entropie, soit la catégorie 1 du NIST face à un ordinateur
  quantique (Grover sur 2^128), en dessous de la catégorie 5 de ML-DSA-87 elle-même. Aucune
  attaque n'est possible sans la clé publique, que seuls les PC du propriétaire connaissent.
- **Windows** : DPAPI chiffre en AES-256 sous une clé dérivée du compte, donc en symétrique.
  La signature Authenticode des binaires et du pilote reste classique.
- **Téléchargements** : le TLS vers GitHub dépend de GitHub. L'intégrité des mises à jour ne
  dépend que de la signature hybride.
- **Déploiement** : un ancien compagnon refuse le préambule `ACCIOPQ1` et une ancienne appli ne
  sait pas l'envoyer. Ordre imposé : compagnon d'abord, puis l'appli. Le socle installé ne lit
  que la signature Ed25519 de 64 octets : le premier socle hybride passe par une installation
  avec retour arrière.

## Étude : une alternative post-quantique à SPAKE2

Le code manuel (`ACCIOCODE1`) faisait un SPAKE2 sur Ed25519, en clair. SPAKE2 est sûr
face à un ordinateur classique. Un attaquant actif doté d'un ordinateur quantique capable de
calculer des logarithmes discrets pourrait, pendant l'échange, tester des codes hors ligne.
Un attaquant passif qui enregistre l'échange pourrait plus tard ouvrir la boîte : elle ne portait
que des valeurs à usage unique, déjà expirées.

Options examinées :

1. **PAKE post-quantique** (CAKE, OCAKE, brouillon CFRG) : rien de normalisé ni d'audité.
   Écarté.
2. **SPAKE2 dans un TLS 1.3 hybride** : protège contre l'enregistrement, mais l'authentification
   reste classique. Utile comme étape, insuffisant comme cible.
3. **Code à forte entropie dans un TLS 1.3 hybride, confirmé par HMAC sur l'exportateur, avec
   Argon2id** : retenu. Le code compte déjà 60 bits, n'est valable que 5 minutes, sert une fois,
   et s'annule après 5 preuves fausses. Argon2id (RFC 9106, 64 Mio, 3 passes) rend chaque essai hors
   ligne coûteux en mémoire et en temps : 2⁶⁰ essais en 5 minutes sont hors de portée, même avec
   l'algorithme de Grover. Toutes les pièces sont normalisées : TLS 1.3 hybride, exportateur TLS,
   Argon2id, HMAC-SHA-256.

Le même principe sécurise le QR code : son jeton devient un secret qui ne circule jamais en clair.

## Association v3

- **QR code** `ACCIO:3:<secret>:<empreinte>:<adresse>[:<port>]`, plus court que la version 2 (le
  code à 4 chiffres ne servait plus), donc même QR code de version 6 avec la flamme. `secret` :
  80 bits, base 32. Format exact et déroulé : `docs/collage.md`, « Première association native ».
- `K = Argon2id(secret, sel = "Accio PC association 3\0" ‖ empreinte du QR, 64 Mio, 3 passes,
  4 voies, 32 octets)`. Vecteurs fixes recoupés avec OpenSSL 3.5.9, la bibliothèque de l'appli.
- Le nom d'appareil de la demande d'appairage au moteur devient `HMAC(K, "nom")` tronqué à
  80 bits : le secret ne passe plus dans la demande.
- Pendant la demande d'appairage, l'appli ouvre le canal hybride avec son certificat encore
  inconnu, prouve sa clé ML-DSA-87 (`ACCIOPQ1`, exigé ici), puis envoie
  `HMAC(K, "preuve" ‖ "A" ‖ exportateur)`. Le PC n'approuve que la demande au nom attendu **et**
  au certificat de cette connexion, puis répond `HMAC(K, "preuve" ‖ "P" ‖ exportateur)`.
  Chacun prouve donc à l'autre qu'il a vu le QR code, sur une connexion dont l'échange de clés
  est hybride. L'appli ne garde la clé ML-DSA-87 du PC qu'après cette preuve : plus de confiance
  aveugle à la première connexion.
- Aucune fenêtre où un appareil non prouvé serait appairé : l'approbation suit la preuve.
- **Code manuel** `ACCIOCODE2` (fait, PC d'abord) : sur le canal TLS 1.3 hybride, avec le
  certificat d'appareil encore inconnu, préambule `ACCIOPQ1` exigé. Le PC envoie un sel aléatoire
  de 16 octets ; `Kc = Argon2id(code, sel)` ; mêmes preuves HMAC dans les deux sens, étiquette
  d'exportateur `EXPORTER-Accio-code-v2` ; après la preuve du PC, ce que porte le QR code. Plus
  rien en clair : le port du canal refuse tout ce qui n'est pas TLS. La dépendance SPAKE2 est
  retirée. Format exact : `docs/collage.md`, « Code manuel d'association ».

## Récupération : clé de propriétaire

Décision du 10 décembre : Trousseau iCloud par défaut, phrase de 12 mots facultative,
proposée après la première session. Conception retenue :

- Une clé ML-DSA-87 par propriétaire, tirée de 16 octets d'entropie (HKDF-SHA-256 puis
  `KeyGen_internal` de FIPS 204). Le Trousseau iCloud synchronise l'entropie ; la phrase en est
  l'encodage BIP-39 en français (quatre lettres suffisent par mot, sans les accents). Vecteurs
  recoupés entre OpenSSL 3.5.9 (appli) et aws-lc (PC).
- Chaque téléphone garde ses propres identités, jamais synchronisées : on retire un téléphone
  perdu sans toucher aux autres.
- Le PC garde la clé publique et l'attestation que le propriétaire a signée pour son identité
  ML-DSA-87. Un nouveau téléphone reconnaît le PC par cette attestation, liée à la preuve
  `ACCIOPQ1` de la connexion, puis se fait admettre par une signature liée à la connexion et à
  son certificat. Le PC n'approuve que sa demande d'accès au moteur, comme pour le QR code.
- Retrait d'un téléphone perdu : signé par la clé, puis remplacement de la clé sur chaque PC
  (nouvelle phrase si l'ancienne était notée).
- Format exact : `docs/collage.md`, « Clé de propriétaire ». Fait côté PC ; l'appli suit.

