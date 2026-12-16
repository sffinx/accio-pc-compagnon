# Installation du socle

Le moteur d'installation est une bibliothèque Rust, utilisée par la ligne de commande.
Le socle et l'application sont des cibles distinctes ; aucune API de boutique n'intervient.
La CLI installe les composants Windows. Un paquet qui déclare une source HTTPS signée active la recherche automatique des mises à jour.

## Alpha privée sous Windows 11 x64

Le manifeste signé sélectionne le moteur par `moteur_natif` (absent ou faux pour
les paquets historiques). Un paquet natif exige `punktfunk-host.exe` et son
processus de capture, interdit le mélange avec l’ancien moteur et désactive les
options NVIDIA et de coordination propres à celui-ci. Son registre et son identité
restent sous `Socle/Moteur/Punktfunk`, protégés et retirés avec les données du socle
uniquement si leur suppression est demandée. Le canal conserve l’identité historique
lorsqu’elle existe. La réparation du pare-feu respecte aussi cette sélection.
La bascule à chaud entre moteurs différents est refusée. Le paquet natif reste en
validation en VM ; cette déclaration ne vaut pas validation du parcours des testeurs.

Le compagnon et l’installateur sont propriétaires. Le budget de signature des exécutables est de 0 €. L’assembleur autosigne l’EXE pour identifier cette livraison dans la politique de la VM administrée. Sur un poste vierge, l’UAC peut afficher « Éditeur inconnu ». Le pilote possède son propre certificat.

Si SmartScreen le propose, le testeur peut accepter « Exécuter quand même ». Si Smart App Control bloque l’application, le testeur peut choisir de le désactiver manuellement. Cette décision réduit la protection de l’ensemble du PC pendant la désactivation. Les versions de Windows 11 disposant des mises à jour correspondantes permettent de le réactiver sans réinstallation. [Paramètres SmartScreen](https://learn.microsoft.com/en-us/windows/security/operating-system-security/virus-and-threat-protection/microsoft-defender-smartscreen/available-settings) · [FAQ Smart App Control](https://support.microsoft.com/fr-fr/windows/security/threat-malware-protection/smart-app-control-frequently-asked-questions)

L’installation du socle vérifie la signature hybride du manifeste (Ed25519 et ML-DSA-87) et ses fichiers, puis contrôle le catalogue du pilote AccioVDD avec Windows. Si le pilote requis est refusé, la transaction annule les étapes engagées. L’installation de l’application pour le compte courant reste accessible séparément.

## Application du compte

`accio-pc application installer` installe l'exécutable courant dans le profil du compte
connecté, avec son reçu SHA-256. Le même paquet fournit le moteur, le pont réseau et leurs licences dans le sous-dossier `Composants`. La signature hybride du manifeste et les empreintes des fichiers sont vérifiées avant utilisation. Un second passage vérifie la copie. Le retrait se lance avec
`accio-pc application retirer` depuis une copie extérieure au dossier installé. Il conserve
les fichiers étrangers ou modifiés et reprend un retrait interrompu. Ces commandes s'exécutent
sans élévation et sans installer de service ni de pilote.

## Hébergement dans le compte

L’ouverture de l’application, ou `accio-pc application demarrer`, suit le service Windows `AccioPC`. Si le service est arrêté ou absent, le compte héberge le bureau physique dans sa session de console déverrouillée. Le moteur, le pont et le presse-papiers utilisent les droits de ce compte. La configuration et les clés de cette instance résident dans `%LOCALAPPDATA%/Accio PC - Autonome`. Les associations du compte et celles du service ont des identités distinctes.

Lorsque le service reprend, l’application ferme ses processus avant de lui rendre le mutex d’hébergement. Le verrouillage de Windows suspend l’hébergement du compte. L’application consulte le service avec le droit de lecture de son état. Une erreur de consultation interrompt l’ouverture et indique sa cause.

## Installation du socle sur Windows

`accio-pc socle installer <dossier>` vérifie le paquet et installe sa version protégée.
Le plan conserve la base des ports et les reçus de chaque étape. Les données du service
sont dans `ProgramData/Accio PC/Socle`. Le pilote d'écran et le bus de manette sont
contrôlés avant la création des règles réseau et du service. Une instance étrangère du
service empêche l'installation. La progression est également disponible via la bibliothèque.

`accio-pc socle retirer` conserve les données. Avec `--donnees`, le compagnon retire
les données du socle et les réglages de l’écran virtuel créés depuis son installation.
Les dossiers de réglages préexistants sont conservés. Le retrait agit sur les composants enregistrés et conserve les versions
préparées indépendamment. Une désinstallation se lance depuis une copie extérieure à la
version retirée. Le paquet déclare le suivi du profil NVIDIA avec `profil_nvidia`.
La compilation du moteur actuel produit `installation-moteur.json` avec cette capacité
activée. Pour un moteur qui ne gère pas ce profil, déclarer `{"profil_nvidia":false}`.
Le script accepte aussi un chemin explicite via `-ConfigurationMoteur`.

Le compagnon vérifie si le profil existe avant de démarrer le service. Un profil existant
reste en place. Pour un profil absent, le moteur confirme dans son dossier de configuration
la création effective par le pilote. Le retrait du socle arrête le service puis supprime
le profil uniquement sur présentation de ce reçu. Une erreur de retrait conserve le reçu.
Sur le PC de développement, seul le cas du profil préexistant a été essayé sur le pilote réel.

## Transactions

`installation::Composant` fournit la détection, l'installation et le retrait d'un composant.
Le plan et l'inventaire sont vérifiés avant une mutation. Un composant déjà présent est conservé
et ne devient pas la propriété de cette installation. La progression fournit `etape`,
`pourcentage`, `etat` et, en cas d'échec, `erreur`.

Le reçu est enregistré avant l'action, puis marqué terminé. Une panne annule les étapes créées
par cet appel en ordre inverse, y compris l'étape partiellement exécutée. Si un retrait échoue,
ses dépendances et leurs reçus restent en place, avec une erreur explicite. Une installation
interrompue demande le retrait des composants enregistrés avant reprise. La désinstallation
suit l'ordre inverse du plan et ne touche qu'aux composants possédés. Le choix de retirer les
données est transmis séparément aux composants.

## Paquets signés

`mises_a_jour::verifier` vérifie la signature hybride de `manifeste.sig` avant de lire le JSON
(crate commune `securite/`, module `publication`). Le fichier fait exactement 4 691 octets :
signature Ed25519 (64 octets) puis signature ML-DSA-87 (FIPS 204, 4 627 octets). Les deux
signent le même message, le contexte `Accio PC - manifeste - signature hybride v2` suivi d'un
octet nul, puis les octets exacts du manifeste. **Les deux doivent être valides** : une seule ne
suffit jamais, et une ancienne signature Ed25519 sur le manifeste nu ne vaut pas pour ce format.
Clés publiques dans le programme (`CLE_PUBLIQUE` et `ressources/publication-mldsa87.cle`) ;
clés privées hors du dépôt. Tant que le fichier de la clé ML-DSA-87 ne contient que des zéros,
aucun paquet n'est accepté. Les tests génèrent des clés distinctes pour chaque scénario.

Passage de l'ancien format : un paquet reçu (installation, préparation, téléchargement) doit
porter la signature hybride. Seule une version **déjà installée** sous `Versions`, ou le reçu de
téléchargement qu'un ancien socle a écrit, peut encore porter la signature Ed25519 seule de
64 octets. Elle se relit pour être remplacée, restaurée, nettoyée ou retirée, jamais pour
activer une nouvelle version. Le nouveau reçu commence par l'en-tête
`Accio PC - recu - signature hybride v2`.

Le manifeste contient `schema` (1), `sequence`, `version` (trois entiers), `plateforme`
(`x86_64-pc-windows-msvc`), `windows_minimum` et `fichiers`. Chaque fichier porte `chemin`,
`taille` et `sha256`. Exemple de structure, sans signature ni empreinte valables :

```json
{"schema":1,"sequence":2,"version":[0,2,0],"plateforme":"x86_64-pc-windows-msvc","windows_minimum":22000,"fichiers":[{"chemin":"accio-pc.exe","taille":3,"sha256":"0000000000000000000000000000000000000000000000000000000000000000"}]}
```

Limites : manifeste de 1 Mio, 1 024 fichiers, 512 Mio par fichier et 1 Gio au total. Chemins
relatifs ASCII, 240 caractères au total et 100 par segment ; remontées, noms DOS réservés,
flux alternatifs, liens et doublons insensibles à la casse refusés. Une séquence déjà traitée
ou une version inférieure est refusée. Le paquet doit contenir `accio-pc.exe`.

`verifier_fichiers` vérifie la taille exacte et SHA-256 en lecture bornée, sur la copie protégée,
avant toute exécution. La bascule du service devra aussi vérifier l'absence de diffusion et
revenir à la version précédente si le nouveau service ne démarre pas.

### Préparation du paquet

Lancer `outils/preparer-paquet.ps1` avec les chemins du compagnon, du pont, du dossier du moteur compilé,
du dossier du pilote, de l'installateur de manette et d'une destination neuve. Fournir aussi
`-Version 0.1.0 -Sequence 1` pour une première version. Le script assemble les exécutables, les
ressources de diffusion, les fichiers de licence et les deux pilotes, puis écrit `manifeste.json`.
La compilation du moteur fournit `fichiers-moteur.json` avec les chemins relatifs à distribuer.
Pour un artefact plus ancien, fournir cette liste explicitement avec `-InventaireMoteur`.
L'assemblage conserve les sous-dossiers et copie uniquement les entrées déclarées.
`-LicencesMoteur` désigne le dossier de mentions associé à ce moteur. Pour Punktfunk,
fournir explicitement ses notices, `moteur-natif/fichiers-moteur.json` et
`moteur-natif/installation-moteur.json`. Le point d’entrée est alors
`engine/punktfunk-host.exe`, accompagné de `punktfunk-capture-worker.exe`.
Les paquets historiques conservent `engine/accio-pc-moteur.exe`.

Pour une distribution signée, utiliser les binaires définitifs et le catalogue du pilote signé
avant de préparer le paquet. Passer `-EditeursEcran` et `-EditeursManette` au script,
chacun avec une à seize empreintes SHA-256 du certificat signataire autorisé pour ce pilote.
Les deux listes font partie du manifeste signé. Leur absence convient à un assemblage de
développement. La vérification d'un paquet installable exige les deux listes. La copie
des exécutables exige un dossier de version vide.
Signer ensuite `manifeste.json` avec l'outil de publication, jamais livré :
`cargo run -p accio-pc-securite --features outil-publication --bin accio-publication -- signer <dossier>`.
Il lit sur l'entrée standard deux lignes hexadécimales, la clé Ed25519 puis la clé ML-DSA-87
(PKCS#8). Il refuse des clés autres que celles compilées dans le compagnon
(`accio_pc_securite::publication::ACCIO`), puis écrit `manifeste.sig` après avoir revérifié les
deux signatures avec ces clés. `verifier <dossier>` refait ce contrôle sur un paquet signé. Les clés privées
ne touchent pas le disque en clair : l'appelant les déchiffre (DPAPI du compte) et les transmet
par l'entrée standard. `generer-mldsa87 <fichier>` crée la clé ML-DSA-87 une seule fois, écrit
la clé publique et rend la clé privée sur la sortie standard ; `empreinte <fichier>` affiche la
SHA-256 d'une clé publique pour la comparer hors ligne. Toute modification ultérieure d'un
binaire exige de régénérer le manifeste et sa signature.

`accio-pc verifier-paquet <dossier>` contrôle le manifeste, la compatibilité Windows et le contenu
du paquet sans installation. La vérification Authenticode du pilote intervient à sa propre étape.
Le contrôle du manifeste exige le compagnon, le pont, l'exécutable du moteur, l'INF, la DLL et le
catalogue de l'écran ainsi que le programme d'installation de la manette.

Avec les droits administrateur, `accio-pc socle preparer <dossier>` prépare une version
sous `Program Files/Accio PC/Versions/<séquence>`. Le répertoire de versions est réservé
au système et aux administrateurs. Les octets du manifeste et de sa signature vérifiés en mémoire
accompagnent la copie. Le nom définitif apparaît après vérification de toute la version.
Une relance contrôle la version existante. Une préparation interrompue peut reprendre si elle
contient uniquement des entrées prévues. Cette étape laisse la version active en service.

### Coordination de la diffusion

Le manifeste signé peut déclarer `coordination_diffusion`. Le service lance alors le moteur
avec `--coordination-diffusion-v1`. Une demande de lancement ou de reprise garde un accès
partagé au fichier `diffusion.lock` du dossier de configuration jusqu'à l'expiration de la
négociation ou à la libération de la session. La maintenance exige un accès exclusif.
Une nouvelle demande pendant cette réservation reçoit le statut 503. Le moteur précédent
et les paquets sans cette déclaration continuent avec leurs arguments d'origine.

### Veille du socle

La tâche `veille.yml` prévoit un audit hebdomadaire et un lancement manuel. Chaque module Go et
le verrou Rust sont audités indépendamment. Dependabot propose les versions des bibliothèques
sur des branches soumises à la CI. `outils/veille-amont.ps1` consulte les révisions et les avis
publics de Punktfunk et du réseau. Le moteur intégré est épinglé par révision, arbre adapté
et empreinte du patch dans `moteur-natif/source.json`. Un écart amont est signalé sans modifier
ces références : les adaptations Windows et iOS doivent être validées ensemble. La CI ne
compile plus le moteur historique. Les nouveaux paquets exigent `moteur_natif: true`, les deux
exécutables natifs et un inventaire explicite de leurs licences. Les anciennes versions restent
lisibles par le socle pour la migration et la restauration ; cela ne valide pas leur redistribution.

## Commandes système

`processus::executer` transmet les arguments séparément, sans interpréteur de commandes,
lance sans fenêtre et limite chacune des deux sorties à 256 Kio. Le délai est obligatoire.
Un objet tâche Windows arrête aussi les descendants au dépassement du délai. Les sorties
restent des octets : leur encodage dépend du programme appelé et n'est pas deviné.

## Adaptateurs Windows

`installation_windows` réutilise les modules du service, des droits et du pare-feu. Les chemins
système viennent de Windows, pas des variables d'environnement du lanceur. La configuration
SCM précise le binaire installé et le démarrage automatique ; sa relecture vérifie les arguments,
le compte système et le type de démarrage avant un retrait. Un service absent est déjà retiré ;
un service qui ne s'arrête pas en 30 secondes n'est pas supprimé.

Les règles persistantes ont des noms propres au socle ou à l'essai. Leur programme, protocole,
ports, adresses, profils, direction, état et interfaces doivent correspondre avant retrait.
Une règle modifiée ou remplacée produit une erreur. La règle du collage suit séparément la durée
de son écoute. Aucun retrait global du groupe n'intervient dans ces adaptateurs.

`fichiers::copier` ne copie que les chemins déclarés, sans écrasement, avec contrôle du contenu
après copie. L'appelant doit avoir protégé la destination. Le retrait d'un arbre valide d'abord
sa racine et toutes ses entrées ; aucun lien ni chemin remontant n'est accepté.

`signature::verifier` lance un auxiliaire limité à 60 secondes : WinVerifyTrust vérifie la
signature et les révocations sans fenêtre, puis SHA-256 du certificat signataire doit appartenir
à la liste configurée. Aucun certificat ni éditeur n'est ajouté aux magasins de Windows.
La commande auxiliaire est `verifier-signature <fichier> <empreinte SHA-256 du certificat>…`.

Depuis une console élevée de la session interactive de la VM, lancer `outils/essai-installation-composants.ps1 -Executable <accio-pc.exe> -Moteur <engine>
-Rapport <rapport.txt>`. Il refuse un service ou pilote Accio déjà présent, n'installe aucun pilote
et ne connecte aucun compte. Il vérifie service, moteur prêt, règles, données, relance idempotente,
retrait puis annulation d'une panne synthétique. Le script contrôle indépendamment les traces.
Les dossiers retirés figurent dans son rapport. Le journal de mission T2 documente séparément le parcours de l’EXE 0.1.10 en VM, le profil NVIDIA sur RTX 3070 et la reprise d’une mise à jour de laboratoire.

L’adaptateur SCM réserve la diffusion avant de changer de version. Il vérifie la configuration
du service et les règles existantes, change les chemins des programmes autorisés, puis essaie le
démarrage. Si Windows refuse ce démarrage, il rétablit les règles et le service précédents.
L’essai isolé exige que le moteur précédent réponde à nouveau après cette panne.

La commande `accio-pc socle activer` applique le paquet reçu dans le cache privé. Elle garde
les pilotes en place lorsque leurs fichiers et certificats correspondent à ceux de la version active.
Une diffusion en cours reporte la bascule. Le reçu permet de rétablir la dernière version validée
si l’activation a été interrompue. Le moteur écrit son état à côté du fichier de configuration
de l’instance pour que le dossier du programme reste vérifiable après le démarrage.

## Essai local depuis le bureau

Un administrateur peut exécuter `accio-pc socle proposer <dossier>` hors session sur un PC
déjà installé. La commande accepte uniquement un paquet natif signé par les clés de publication,
facultatif, plus récent, avec les mêmes pilotes, éditeurs et source de mise à jour. Elle refuse
de remplacer une offre en attente. Le reçu privé devient visible après vérification de la copie.
Dans Réglages, cliquer sur Installer. Le service vérifie le paquet une seconde fois et conserve
la procédure normale de reprise. Aucune publication en ligne ne résulte de cette commande.

Réserver une séquence unique par paquet signé, y compris pour un essai local. Pour diffuser
un correctif distinct ensuite, utiliser une séquence supérieure et une version au moins égale.

## Recherche automatique

À la préparation d’un paquet, `-SourceMiseAJour` désigne le répertoire HTTPS qui contient le manifeste,
sa signature et ses fichiers. La signature hybride couvre aussi cette adresse. Pour un paquet de
développement local, le paramètre est facultatif.

Une recherche demandée depuis le bureau libère le canal pendant le téléchargement.
Une seule recherche manuelle peut être en cours. Les abonnés reçoivent les changements
d’état, y compris si le minimum signé impose une mise à jour avant la fin de la réception.
Après une restauration, le bureau ne propose plus d’activer une séquence déjà refusée.
Une nouvelle recherche permet de recevoir la correction. Le minimum signé reste applicable.

L’installation avec source enregistre la tâche « Accio PC - mise à jour » dans le Planificateur
Windows. Elle lance `accio-pc socle synchroniser` avec le compte système, une minute après
le démarrage et toutes les quinze minutes. Un flux actif reporte la vérification. La tâche reprend
une bascule interrompue avant de contacter le serveur. Lorsque le manifeste correspond à la version
installée, seuls le manifeste et sa signature sont téléchargés. La tâche suit l’exécutable de la
version validée, y compris au retour à la version précédente. La désinstallation la retire.

Le déclenchement et le compte de service utilisent les API du Planificateur de tâches.
[Enregistrement des tâches Windows](https://learn.microsoft.com/en-us/windows/win32/taskschd/taskfolder-registertask).
[Intervalle de répétition](https://learn.microsoft.com/en-us/windows/win32/taskschd/repetitionpattern).

## Télécharger une version

Sur un socle installé, `accio-pc socle telecharger <adresse-https>` lit `manifeste.json` et
`manifeste.sig` à cette adresse. Le client HTTPS de Windows exige une réponse 200 et applique les
limites signées. Le socle vérifie la signature, la séquence et la version avant de demander les
fichiers. Il vérifie leurs tailles et empreintes avant de renommer le dossier de préparation.
La commande renvoie le chemin du paquet dans le cache privé. Un second appel vérifie la copie
existante. Le cache conserve aussi le dernier manifeste authentifié avant le transfert des fichiers.
Une reprise accepte le même manifeste ou une séquence supérieure avec une version au moins égale.
Une autre signature valide pour un contenu différent de même séquence est refusée.
Après une coupure, les fichiers déjà complets sont relus et vérifiés avant réutilisation.
Le transfert recommence au début du premier fichier incomplet. Une entrée étrangère bloque
la reprise et reste sur place. Le reçu d'installation permet de retirer ce cache à la désinstallation.
Cette étape peut se dérouler pendant la diffusion. L'activation est une opération distincte.

Le client lit le statut dans les en-têtes fournis par curl, en excluant ceux des tunnels
CONNECT. Il accepte les réponses provisoires sans changement de protocole et exige un
statut final 200. La taille cumulée des en-têtes est bornée séparément de celle du contenu.
Cette méthode évite [l’erreur 43 de curl 8.8.0 avec Schannel](https://github.com/curl/curl/issues/13845).
Un essai avec une adresse donnée en ligne de commande ne valide pas la recherche automatique
depuis l’adresse signée.

## Pilotes, validation en attente

L'adaptateur d'écran vérifie le catalogue avec Windows et la liste d'éditeurs configurée avant
`pnputil /add-driver`. Son reçu distingue un paquet déjà présent du paquet ajouté par nous.
Le nom publié est retrouvé par le contenu exact de l'INF, sans analyser les sorties localisées.
Le périphérique est créé désactivé (`CONFIGFLAG_DISABLED`, `DI_INSTALLDISABLED`). Un écran
actif sans demande annule l’installation. À la première demande d’affichage, le compagnon
appelle `DiInstallDevice` sur cette instance avec le pilote déjà installé. Une propriété PnP
privée mémorise cette étape jusqu’à sa réussite. Les activations suivantes utilisent directement
Configuration Manager. Le masquage désactive le périphérique de façon persistante.
Le retrait vérifie le paquet de chaque périphérique,
puis utilise `pnputil /delete-driver` uniquement pour un paquet ajouté par nous, sans forcer.
Les demandes de redémarrage restent des erreurs explicites, aucun redémarrage n'est déclenché.

L’adaptateur de manette conserve un produit MSI déjà présent avec son service, quelle que
soit sa version. Un inventaire ambigu ou incomplet interrompt la pose. Pour une nouvelle pose,
il vérifie l'empreinte officielle du paquet et Authenticode, puis emploie les arguments silencieux
sans redémarrage. Le retrait MSI utilise l'identifiant réellement relevé après la pose ; aucun
identifiant produit fixe. Seul le produit 1.22.0 posé par cette installation avec un reçu
terminé et identique peut être retiré.

### Alpha privée

L’assembleur `outils/assembler-installateur-alpha.ps1` produit un EXE autonome à partir du paquet authentifié. Le manifeste signé par Ed25519 et ML-DSA-87 couvre aussi le DER public du pilote, fourni à `outils/preparer-paquet.ps1 -CertificatAlpha`. Les clés privées restent hors du paquet.

L’installateur indique la portée de la confiance accordée sur le PC. Le bouton « J’accepte » couvre le certificat d’écran et ses prochains renouvellements par des mises à jour signées. La transaction vérifie le consentement, l’empreinte SHA-256, le manifeste signé et la liste des éditeurs avant d’ajouter le même DER aux magasins machine Root et TrustedPublisher. Elle vérifie ensuite le catalogue avec Windows. Les reçus distinguent les entrées préexistantes des ajouts de cette installation.

La désinstallation depuis les Paramètres ouvre la fenêtre du compagnon. Le choix « Garder les appareils et réglages » est désactivé par défaut. La fenêtre indique les conséquences et attend une confirmation. Lors d’une reprise du retrait, elle redemande confirmation. À l’ouverture d’un ancien assistant, la commande `application comparer` contrôle les manifestes du compte et de l’assistant. Si le bureau installé est plus récent, son empreinte vérifiée permet de l’ouvrir sans rétrograder le profil.

L’EXE s’ouvre depuis la session normale du testeur. Le processus d’origine garde son jeton limité et ouvre l’interface d’administration avec une seule demande UAC. Une fois la phase machine terminée, le premier processus installe ou retire la copie du compagnon dans son propre profil. Les opérations du compagnon et de CiTool s’exécutent sans fenêtre de console. Une interruption de la phase utilisateur est signalée et l’opération peut être relancée.

L’écran facultatif « App Control » concerne uniquement un poste administré avec SAC en Évaluation. Le choix principal est « Continuer sans ». Seul « Activer » autorise l’ajout d’une politique App Control de base dérivée du modèle Microsoft, avec ISG. La politique peut bloquer d’autres applications du poste. Elle cible les empreintes des fichiers du paquet et le certificat propre à cet assemblage pour permettre de rouvrir l’EXE. L’assembleur génère une clé à usage unique et ne livre que la signature et la partie publique. Windows ne connaît pas cet éditeur sur un poste vierge. Le certificat de l’EXE ne rejoint aucun magasin de confiance du testeur. La désinstallation demande confirmation, puis vérifie le reçu machine et l’empreinte de la politique avant de retirer celle-ci. Une nouvelle livraison dont les empreintes changent nécessite une nouvelle autorisation par l’administrateur du parc.

Le test de distribution se déroule dans une VM Windows 11 vierge. Il couvre séparément l’exécution du programme, la confiance du catalogue, le chargement du pilote, le cycle d’affichage et le retrait. Le journal de mission conserve la version, les protections et les résultats effectivement observés.

## Récupération du service

Windows redémarre le service trois secondes après un premier crash, puis quinze secondes après le deuxième. Les crashs suivants le laissent arrêté jusqu’à intervention. Windows remet ce compteur à zéro après une heure sans panne. Un arrêt demandé par l’administrateur reste un arrêt normal.

Le compagnon lance le moteur dès le démarrage. Après des échecs rapprochés, il réessaie après 3, 6 et 12 secondes, puis signale l’erreur et attend une demande de réparation ou un événement de session. Une minute de fonctionnement du moteur remet son compteur de pannes rapprochées à zéro. Un moteur qui se termine pendant l’arrêt de Windows ne provoque aucune relance. Cette supervision s’applique au processus du moteur et reste indépendante du protocole vidéo.

Chaque journal du compagnon conserve le fichier actif et une archive de 2 500 000 octets au maximum chacun. Les fichiers de verrouillage vides coordonnent les écritures des processus. Le journal interne du moteur conserve le fichier actif et jusqu’à cinq archives de 800 000 octets chacune. Les cinq événements de connexion de T6 continuent d’arriver dans le journal du service.
