# Moteur natif en cours d’intégration

Punktfunk est un programme distinct du compagnon propriétaire. Les portions
amont de `accio.patch` sont sous la licence MIT jointe ; les notices de ses
dépendances restent dans le source préparé. Révision et empreinte du patch
sont fixées dans `source.json`. La recette Windows ajoute le stockage autonome
par compte ; l’ABI 86 et le transport restent compatibles avec la recette iOS.

GitHub Actions construit le moteur et son processus de capture avec le runtime
C statique. Cet artefact de validation n’est pas encore incorporé à l’installateur.
Le service courant conserve son moteur jusqu’à la validation du parcours complet.
Le manifeste signé peut sélectionner explicitement `moteur_natif`, avec les deux
binaires de `fichiers-moteur.json` et les options de `installation-moteur.json`.
Le socle prépare alors le profil natif et ses règles réseau. L’installateur natif
doit encore être validé en VM avant toute distribution aux testeurs.
Le préparateur exige un dossier de licences natif explicite, incluant les dépendances.

Le pont réseau accepte `-natif` : seul UDP `base + 9` transporte les échanges
natifs chiffrés, avec TCP `base - 3` pour le canal Accio existant. L’hôte natif
doit être lancé explicitement sur `base + 9`. Son endpoint partage ce socket
entre QUIC et les médias chiffrés. L’administration reste locale ; aucun port
historique supplémentaire n’est ouvert en mode natif. Le service sélectionne
ce mode lorsqu’il reçoit son dossier natif explicite. Les tests utilisent une coordination Tailscale locale,
sans compte externe, et vérifient les échanges, les refus et la pause/reprise.

Le profil autonome sélectionne aussi le moteur du manifeste vérifié. Il utilise
le compte connecté sans élévation, son écran principal tel quel et son dossier
local distinct de celui du service. Son identité DPAPI est liée au compte ; les
droits refusent les autres utilisateurs. Un profil natif déjà créé n’est jamais
réimporté depuis l’ancien moteur. Le lancement ne reçoit aucun assistant système
de préparation d’écran et n’installe aucun périphérique.

Validation locale sans élévation : deux démarrages conservent la même identité,
le contrôle HTTPS épinglé et le canal Accio fonctionnent, un client synthétique
reçoit 30 images H.264 et 30 blocs audio puis est révoqué. Ce test court ne mesure
pas la parité de fluidité sur iPhone. Les tests de stockage du compte sont ignorés
sur le runner administrateur ; leur exécution locale explicite est consignée.

Échange de clés : `accio.patch` limite le fournisseur TLS des pairs Punktfunk
(`crates/core/punktfunk-core/src/tls/kx.rs`) aux groupes hybrides de la RFC 10024,
SecP384r1MLKEM1024 d’abord, puis X25519MLKEM768 et SecP256r1MLKEM768. Il sert à la
session QUIC et à l’administration HTTPS. Un pair sans groupe hybride échoue à la
poignée de main, sans repli classique ; les essais du module vérifient les refus
dans les deux sens.
