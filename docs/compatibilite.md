# Compatibilité : n'importe quel PC

Exigence : le compagnon marche sur n'importe quel PC Windows, quels que soient le processeur, la
carte graphique, le compte et le réseau. Chaque module en tient compte. Ce qui ne peut pas
marcher est **détecté et dit clairement** à l'utilisateur, jamais une panne silencieuse.

Statut : **à faire**, **fait** (code), **vérifié** (essai réel), **ici impossible** (matériel
absent de ce PC de développement : à signaler à chaque version).

> Référence historique des essais antérieurs à la migration du moteur. Les mentions « fait » et « vérifié » ci-dessous ne valent pas validation Punktfunk. Les recettes et paramètres de l’ancien moteur restent décrits ici pour conserver les résultats, pas pour être réappliqués. Les validations natives courantes sont consignées dans le journal de mission.

## Système

| Cas | À faire | Statut |
|---|---|---|
| Windows 11 Famille, Pro, Entreprise, Éducation (22H2 et plus) | Même installation partout ; Windows Sandbox seulement en Pro pour les essais | à faire |
| Windows 10 | Le moteur exige Windows 11 (conception 3.1). Décision du 2026-12-03 : refus clair à l'installation pour l'instant ; prise en charge étudiée plus tard | à faire |
| Mode S | Installation impossible hors du Store : refus clair | à faire |
| Smart App Control actif | Acceptation fondée sur le verdict de la politique active ; ne pas assimiler absence de signature commerciale et blocage systématique. Pour l’alpha, suivre le parcours administré documenté, avec consentement distinct et validation en VM | à faire |
| Processeur ARM64 (Snapdragon) | Pilote d'écran ARM64 (le dérivé le permet) ; moteur et encodeur à vérifier : sinon refus clair | ici impossible |
| Langue de Windows autre que le français | Aucun nom de groupe ou de compte écrit en toutes lettres : SID seulement ; interface en français, puis anglais | fait pour le service, le canal, le pare-feu et les dossiers (SDDL : SID seulement) ; interface à faire |
| Nom de compte ou chemin avec accents, espaces, caractères non latins | Chemins en UTF-16 partout | fait (essais sur ce PC, chemins accentués) |

## Processeur et carte graphique

| Cas | À faire | Statut |
|---|---|---|
| NVIDIA (NVENC) | Encodeur HEVC ou H.264 selon la génération | vérifié (RTX 3070) |
| AMD (AMF) | Encodeur choisi par `src/materiel.rs`, config du moteur adaptée | fait (`src/config_moteur.rs` : `encoder = amdvce`, carte en `adapter_name`) ; ici impossible |
| Intel (Quick Sync) | Idem | fait (`encoder = quicksync`) ; ici impossible |
| Portable hybride (Intel ou AMD intégré + NVIDIA ou AMD dédié) | L'écran virtuel rend et le moteur encode **sur la même carte** : choisir la carte de l'encodeur, la donner au pilote (`<gpu>`) et au moteur (`adapter_name`) | fait pour le pilote (`Materiel::carte_encodeur`, relevée par `ecran-etat`) et pour le moteur (même carte en `adapter_name`, relevée par le service à chaque lancement) ; ici impossible (une seule carte) |
| Plusieurs cartes, carte externe débranchée | Détection sur événement, choix refait | à faire |
| Aucun encodeur matériel | Encodage logiciel limité à 30 i/s, message clair (conception 9) | fait pour le moteur : `encoder = software` sans carte connue, et si l'encodeur choisi échoue, le moteur essaie lui-même les autres, logiciel compris. Limite à 30 i/s et message : à faire (interface et appli) |
| Carte sans HEVC | H.264 | fait : le moteur n'annonce HEVC que si l'encodeur le prend en charge (`hevc_mode` par défaut), l'appareil passe alors en H.264 ; ici impossible (la RTX 3070 encode HEVC) |
| Processeurs AMD ou Intel, vieux ou récents | Rien de spécifique au processeur dans le code ; Windows 11 garantit le minimum | fait |
| Carte qui encode l'AV1 : NVIDIA RTX 40 et 50, AMD Radeon RX 7000 et 9000 ou Ryzen 7040 et plus récents, Intel Arc ou Core Ultra | Le moteur sonde l'encodeur (NVENC, AMF, Quick Sync) et n'annonce l'AV1 que s'il s'ouvre. L'appli le demande quand l'iPhone prouve qu'il le décode par le matériel (A17 Pro, M3 et plus récents) et que la couleur complète 4:4:4 n'est pas demandée ; sinon HEVC, puis H.264. Négociation du protocole commun, la même pour Android, macOS et Linux | fait (appli) ; ici impossible : la RTX 3070 (Ampere) n'encode pas l'AV1, ce PC reste en HEVC |
| Débit de la session | Débit automatique du moteur sous le plafond de l'appli (réglage, 6 Mb/s en mode données, 4 Mb/s en mode économie d'iOS) : il baisse quand le réseau faiblit | fait (appli) ; simulé, essai réel à faire |

## Écrans

| Cas | À faire | Statut |
|---|---|---|
| PC sans écran branché | L'écran virtuel suffit ; `ecran.modes` : `cote`, `meme` et `telquel` en `aucun_ecran` | fait (essais unitaires) ; ici impossible (écran branché) |
| Plusieurs écrans, HDR, haute fréquence, portrait, échelle de 100 à 300 % | Disposition d'avant restaurée telle quelle ; HDR de la session selon l'appareil | à faire |
| Autre logiciel d'écran virtuel (Parsec, SudoVDA, Virtual Display Driver) | Coexistence : installation sans les redémarrer (vérifié), session sans les toucher | vérifié pour l'installation |
| Autre logiciel qui rallume les écrans (gestion d’écran d’un autre logiciel de diffusion) | Détecté dans le diagnostic (constaté sur ce PC, conception 3.6) | à faire |

## Comptes et sessions

| Cas | À faire | Statut |
|---|---|---|
| Compte sans droits d'administrateur | Installation : l'UAC demande un mot de passe d'administrateur ; ensuite tout marche pour ce compte | à faire |
| Plusieurs comptes, changement rapide d'utilisateur | Le service suit la session de la console (fait) ; les droits du canal passent au nouveau compte, les clients de l'autre session sont déconnectés | fait ; vérifié : client d'une autre session refusé, droits remplacés pour tout le tube (essai unitaire) ; vrai changement de compte non essayé |
| Session verrouillée, fenêtre UAC | Capturées (moteur sous le compte système) | vérifié |
| Bureau à distance (RDP) ouvert | Pas de session de console : le dire, ne rien casser | à faire |
| Presse-papiers du collage, service en session 0 | Processus d'aide lancé dans la session de la console, relancé à chaque changement de session ; une autre appli qui copie ensuite n'attend pas (l'aide traite ses messages) | vérifié sans service et depuis le service en session 0, copie et collage TLS mutuels le 2026-12-03 ; après un changement de compte : à vérifier |

## Réseau

| Cas | À faire | Statut |
|---|---|---|
| Ports déjà pris (autre logiciel de diffusion, profil personnel sur 48984-49010) | **Détecter et choisir une plage libre**, la même pour le moteur, le pont et le pare-feu, et l'annoncer à l'appli (QR code) | fait (`src/ports.rs`, `src/config_moteur.rs`) ; vérifié : plage du profil personnel vue prise, 48889 choisie, moteur sur TCP 48884, 48889, 48890 et 48910 (essai du service du 2026-12-03) |
| Tailscale officiel déjà installé | Coexistence : notre nœud intégré à côté | vérifié (essai réel du 2026-12-02) |
| Réseau d'entreprise, proxy, Tailscale bloqué | L'accès partout le dit ; le réseau local reste possible | à faire |
| IPv6 seulement, VPN, Wi-Fi | À essayer ; adresses lues sans supposer IPv4 | à faire |
| Pare-feu d'un antivirus tiers | Le diagnostic le signale si les ports ne répondent pas | à faire |
| Règles de blocage nées d'une invite du pare-feu annulée | `pare_feu::installer` (et « Réparer ») retire toute règle hors du groupe qui vise nos programmes | vérifié (deux règles de blocage du moteur d'essai retirées, port ouvert ensuite, vu de WSL) |
| Réseau d'abord classé « public » par Windows | Règles sur tous les profils, réseau local seulement pour le moteur | fait |

## Énergie et matériel annexe

| Cas | À faire | Statut |
|---|---|---|
| Portable sur batterie, veille moderne, veille prolongée | Prévenir l'iPhone avant la veille ; réveil par le réseau si la carte le permet | préavis fait (`pc.evenement` : veille, verrouillage, déverrouillage, arrêt, signalés par le service ; essais unitaires) ; avis de Windows (`PBT_APMSUSPEND`) en veille moderne (S0) : à vérifier sur un portable ; réveil par le réseau à faire |
| Manette : pilote de manette virtuelle absent | Le moteur en a besoin pour les manettes : l'installer avec le compagnon (licence et nom affiché à vérifier), sinon manette indisponible avec un message | à faire |
| Aucune sortie audio | Son indisponible, image normale | à faire |

## Sécurité et logiciels tiers

| Cas | À faire | Statut |
|---|---|---|
| Antivirus (faux positifs) | Pas de compression d'exécutable ; envoi à Microsoft si détection (conception 7) | à faire |
| Dossiers squattés sous ProgramData | Refusés (`src/dossiers.rs`) | vérifié |
| Clé privée du moteur (aussi celle du collage) | Chiffrée par DPAPI avec la clé de la machine (`cle.dpapi`) ; un ancien `cle.pem` est chiffré, relu et comparé avant effacement | vérifié par le service sous le compte système le 2026-12-03, certificat conservé ; copie chiffrée corrompue ou différente : migration refusée, ancienne clé conservée (essai unitaire) |
| Appli Accio PC actuelle (collage) | Anciens messages inchangés, même certificat présenté | vérifié avec le client d'essai et OpenSSL (TLS 1.3 et 1.2) ; avec l'appli : à faire |
| Autre logiciel de diffusion ou Tailscale déjà installé | Jamais modifié | Le profil Accio PC doit rester indépendant. Coexistence observée avec deux profils personnels lors des essais du 3 décembre ; diagnostic et nouvelle validation native à compléter. |
