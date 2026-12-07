// Accio PC, pont réseau : l'accès partout du compagnon PC.
//
// Un nœud Tailscale intégré (tsnet : WireGuard et pile réseau dans ce processus, sans pilote ni
// service Tailscale) relaie vers le moteur de streaming les ports dont l'appli iPhone a besoin,
// et seulement eux :
//
//	TCP : base - 5 (HTTPS), base - 3 (collage, TLS mutuel), base (HTTP), base + 21 (RTSP) ;
//	UDP : base + 9 (vidéo), base + 10 (contrôle), base + 11 (audio), base + 13 (micro).
//
// Avec -natif : UDP base + 9 (transport natif chiffré) et TCP base - 3 (canal Accio).
// Aucun port de l'ancien moteur n'est ajouté automatiquement dans ce mode.
//
// L'administration du moteur (base + 1) n'est jamais relayée. Seuls les appareils du même compte
// que le PC passent (sauf -autres-comptes). Le moteur voit chaque appareil comme venant de ce PC :
// il doit exiger le chiffrement du flux sur le réseau local aussi.
//
// Processus à part, lancé par le service du compagnon : une panne du réseau ne fait pas tomber le
// service, qui le relance.
//
//	accio-pc-reseau -dossier <état> -nom <nom du PC> [-base 48989]
//
// Entrée : une commande par ligne : connexion, prolonger, pause, reprise, deconnexion, arret. La
// fin de l'entrée (service arrêté) arrête le pont.
// Sortie : l'état en JSON, une ligne à chaque changement (voir Etat). Le lien de connexion n'y va
// que pour le service : jamais dans un journal.
// Erreurs : journal en français, sans lien ni adresse.
//
// Compiler avec -tags ts_omit_logtail (vérifié à la compilation, voir sans_envoi_journaux.go).
package main

import (
	"bufio"
	"encoding/json"
	"flag"
	"fmt"
	"net/netip"
	"os"
	"os/signal"
	"strings"
	"sync"
	"time"
)

func main() {
	dossier := flag.String("dossier", "", "dossier d'état du nœud (sa clé : réservé au système)")
	nom := flag.String("nom", "", "nom du PC dans le réseau")
	base := flag.Int("base", 48989, "port de base du moteur")
	natif := flag.Bool("natif", false, "relayer uniquement le transport natif et le canal Accio")
	cible := flag.String("cible", "127.0.0.1", "adresse du moteur (boucle locale)")
	autres := flag.Bool("autres-comptes", false, "accepter les appareils des autres comptes du réseau")
	controle := flag.String("controle", "", "serveur de coordination (essais seulement)")
	flag.Parse()

	var sortie sync.Mutex
	enc := json.NewEncoder(os.Stdout)
	publier := func(e Etat) {
		sortie.Lock()
		defer sortie.Unlock()
		_ = enc.Encode(e)
	}
	journal := func(m string) {
		fmt.Fprintf(os.Stderr, "%s %s\n", time.Now().Format("2006-01-02 15:04:05"), m)
	}

	adresse, err := netip.ParseAddr(*cible)
	if err != nil {
		journal("adresse du moteur invalide")
		os.Exit(2)
	}
	p, err := Nouveau(Config{
		Dossier:       *dossier,
		Nom:           *nom,
		Base:          *base,
		Natif:         *natif,
		Cible:         adresse,
		AutresComptes: *autres,
		ControlURL:    *controle,
	}, publier, journal)
	if err != nil {
		journal(err.Error())
		os.Exit(2)
	}
	if err := p.Demarrer(); err != nil {
		journal(err.Error())
		os.Exit(1)
	}

	interruption := make(chan os.Signal, 1)
	signal.Notify(interruption, os.Interrupt)
	go func() {
		<-interruption
		journal("arrêt demandé")
		p.Arreter()
		os.Exit(0)
	}()

	lignes := bufio.NewScanner(os.Stdin)
	for lignes.Scan() {
		switch commande := strings.TrimSpace(lignes.Text()); commande {
		case "":
		case "connexion":
			p.Connexion()
		case "prolonger":
			p.Prolonger()
		case "pause":
			p.Pause(true)
		case "reprise":
			p.Pause(false)
		case "deconnexion":
			p.Deconnexion()
		case "arret":
			p.Arreter()
			journal("arrêté")
			return
		default:
			journal("commande inconnue")
		}
	}
	// Entrée fermée : le service s'est arrêté
	p.Arreter()
	journal("arrêté (entrée fermée)")
}
