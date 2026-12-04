# Installation du socle

Le moteur d'installation est une bibliothèque Rust, utilisée par la ligne de commande.
Le socle et l'application sont des cibles distinctes ; aucune API de boutique n'intervient.
Le raccordement des composants Windows et de la mise à jour automatique est en cours.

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

`mises_a_jour::verifier` vérifie la signature Ed25519 détachée de 64 octets sur les octets exacts
du manifeste, avant de lire son JSON. Clé publique dans le code ; clé privée hors du dépôt.
Les tests génèrent une clé distincte pour chaque scénario.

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

## Commandes système

`processus::executer` transmet les arguments séparément, sans interpréteur de commandes,
lance sans fenêtre et limite chacune des deux sorties à 256 Kio. Le délai est obligatoire.
Un objet tâche Windows arrête aussi les descendants au dépassement du délai. Les sorties
restent des octets : leur encodage dépend du programme appelé et n'est pas deviné.
