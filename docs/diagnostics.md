# Destination des rapports de diagnostic

Le serveur de dépôt peut changer sans mise à jour des applications. Seul l’opérateur qui détient les clés de publication peut changer sa destination. Les clients n’acceptent aucune adresse fournie par un champ de texte, un autre appareil ou une redirection HTTP.

## Exploitation

Depuis la racine du dépôt du compagnon, sous PowerShell 7.6, utiliser les commandes ci-dessous. Le nom de domaine de l’exemple est fictif.

| Opération | Commande |
| --- | --- |
| Lire la configuration publiée et vérifier les signatures | `./outils/configurer-diagnostics.ps1 -Etat` |
| Tester le nouveau serveur sans rapport et sans signature | `./outils/configurer-diagnostics.ps1 -Serveur https://rapports.example.org -Tester` |
| Choisir un serveur ou renouveler sa validité | `./outils/configurer-diagnostics.ps1 -Serveur https://rapports.example.org -Publier` |
| Suspendre la collecte, même si le serveur précédent a disparu | `./outils/configurer-diagnostics.ps1 -Suspendre -Publier` |

Sans `-Publier`, les commandes de changement et de suspension produisent seulement un fichier local signé. Les modes `-Etat` et `-Tester` ne signent rien. L’outil de signature est celui du projet. Pour préparer son emplacement par défaut sur un nouveau poste de publication, exécuter `cargo build --locked --release --target-dir "$env:LOCALAPPDATA\AccioPC-dev\publication-diagnostics" -p accio-pc-securite --bin accio-publication --features outil-publication` dans une copie de confiance. Il est aussi possible de préciser `-Outil`. Conserver le coffre existant.

La commande de publication sonde le dépôt avant de signer une nouvelle adresse. Elle ne modifie que `windows/alpha/diagnostics/destination.bin` sur la branche `gh-pages`, puis contrôle le SHA-256 servi en HTTPS. La réponse de la sonde valide le protocole. Elle ne prouve ni l’écriture durable d’un vrai rapport ni la disponibilité de la consultation privée. Tester les deux avant activation. Le nom du serveur est public. Ne jamais inclure d’identifiant ou de secret.

## Changement de serveur

- Pour remplacer le VPS derrière le même domaine, suspendre la collecte avant de libérer l’ancien serveur. Contrôler le nouveau certificat TLS et le dépôt, puis republier l’origine. Si le propriétaire du domaine change, le retirer de la configuration avant toute cession. Les clients distinguent les origines HTTPS, pas les machines physiques.
- Pour changer de domaine ou de port, publier la nouvelle origine. L’autorisation précédente ne s’y applique pas. Il faut donner un nouvel accord sur le PC. Les anciens rapports ne sont jamais réadressés.
- Sans serveur, laisser la destination suspendue. La création d’un fichier local reste possible. L’utilisateur décide de sa conservation. Aucun export local n’est envoyé automatiquement.
- Renouveler l’annonce avant son expiration à 30 jours. Une annonce absente, périmée, invalide ou antérieure à celle déjà acceptée bloque les dépôts. Les clients vérifient l’annuaire avant chaque lot. La propagation dépend du cache HTTPS et ne rappelle pas un envoi déjà parti.

## Données

Le compagnon demande l’accord avant l’envoi automatique. Le retrait supprime les rapports automatiques en attente du compte. Les rapports manuels sont des décisions distinctes. Les envois échoués sont protégés par Windows et expirent après 72 heures. Le nettoyage s’effectue à la prochaine exécution. Le compagnon réessaie à l’ouverture puis toutes les minutes pendant son fonctionnement. L’installateur peut enregistrer un rapport local même si la fenêtre principale ne démarre pas.

Le compagnon ne relaie jamais au collecteur les journaux libres du téléphone. Un incident automatique du téléphone peut fournir un résumé si les deux utilisateurs ont accepté. Les champs numériques mobiles facultatifs sont, dans l’ordre, le numéro de build, la fréquence demandée, la fréquence en centièmes, les pertes en centièmes de pourcentage, l’aller-retour, sa variation et le temps hôte en microsecondes, le débit en kbit/s, la largeur, la hauteur, le Wi-Fi et le réseau mobile. Une valeur indisponible est nulle. L’encodage facultatif donne la durée moyenne en microsecondes et la part des dépassements en pourcentage.

## Contrat de dépôt

Seul `POST /accio/v1/rapports` est nécessaire. Le corps est un JSON de 1 500 000 octets au maximum. Le serveur confirme l’enregistrement avec le statut 201 et la référence exacte en texte brut. Un nouvel envoi identique renvoie 200 et cette même référence. Une référence identique portant un autre contenu est refusée. Aucune consultation publique. La sonde envoie uniquement un défi aléatoire sur cette route. La réponse attendue est `accio-diagnostics-v1/` suivi du défi, sans retour à la ligne.
