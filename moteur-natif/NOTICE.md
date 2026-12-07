# Moteur natif en cours d’intégration

Punktfunk est un programme distinct du compagnon propriétaire. Les portions
amont de `accio.patch` sont sous la licence MIT jointe ; les notices de ses
dépendances restent dans le source préparé. Révision et empreinte du patch
sont fixées dans `source.json`, identiques à celles du client iOS.

GitHub Actions construit le moteur et son processus de capture avec le runtime
C statique. Cet artefact de validation n’est pas encore incorporé à l’installateur.
Le service courant conserve son moteur jusqu’à la validation du parcours complet.

Le pont réseau accepte `-natif` : seul UDP `base + 9` transporte les échanges
natifs chiffrés, avec TCP `base - 3` pour le canal Accio existant. L’hôte natif
doit être lancé explicitement sur `base + 9`. Son endpoint partage ce socket
entre QUIC et les médias chiffrés. L’administration reste locale ; aucun port
historique supplémentaire n’est ouvert en mode natif. Le service ne sélectionne
pas encore ce mode. Les tests utilisent une coordination Tailscale locale,
sans compte externe, et vérifient les échanges, les refus et la pause/reprise.
