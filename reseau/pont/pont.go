package main

import (
	"context"
	"errors"
	"fmt"
	"net"
	"net/netip"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"time"

	"tailscale.com/client/local"
	"tailscale.com/ipn"
	"tailscale.com/tailcfg"
	"tailscale.com/tsnet"
	"tailscale.com/types/logger"
)

// Ports relayés, en décalage du port de base du moteur (son port HTTP). L'administration du
// moteur (base + 1) n'est jamais relayée.
var (
	decalagesTCP = []int{-5, -3, 0, 21} // HTTPS, collage (TLS mutuel), HTTP, RTSP
	decalagesUDP = []int{9, 10, 11, 13} // vidéo, contrôle, audio, micro
)

// Config : réglages du pont, fixés au lancement.
type Config struct {
	Dossier       string         // état du nœud (sa clé : dossier réservé au système)
	Nom           string         // nom du PC dans le réseau
	Base          int            // port de base du moteur
	Natif         bool           // UDP base + 9 et canal Accio TCP base - 3 seulement
	Cible         netip.Addr     // adresse du moteur (boucle locale)
	AutresComptes bool           // accepter les appareils des autres comptes du réseau
	ControlURL    string         // serveur de coordination (essais seulement)
	Store         ipn.StateStore // stockage de l'état (essais seulement ; sinon dans Dossier)
}

// Etat : ce que le pont publie à chaque changement.
type Etat struct {
	// demarrage, connexion-requise, approbation-requise, actif, pause
	Etat string `json:"etat"`
	// Lien de connexion au compte ou de prolongation. Contient une clé temporaire : il va au
	// service, qui le passe à l'interface, et jamais dans un journal.
	Lien       string `json:"lien,omitempty"`
	Compte     string `json:"compte,omitempty"`
	Nom        string `json:"nom,omitempty"`        // nom complet du PC dans le réseau
	Adresse    string `json:"adresse,omitempty"`    // adresse IPv4 du PC dans le réseau
	Expiration int64  `json:"expiration,omitempty"` // fin de la connexion (secondes Unix), 0 : aucune
	Relais     bool   `json:"relais"`               // tous les ports relayés sont ouverts
	Erreur     string `json:"erreur,omitempty"`
}

// Pont : un nœud Tailscale intégré qui relaie vers le moteur les ports de l'appli iPhone.
type Pont struct {
	cfg      Config
	portsTCP []int
	portsUDP []int
	publier  func(Etat)
	journal  func(string)

	s       *tsnet.Server
	lc      *local.Client
	ctx     context.Context
	arreter context.CancelFunc

	calcul      sync.Mutex // un calcul de l'état à la fois
	mu          sync.Mutex // le reste
	emis        Etat
	dejaEmis    bool
	utilisateur tailcfg.UserID
	tcpOuverts  int
	ipUDP       netip.Addr
	udp         []net.PacketConn
	erreur      string
}

// Nouveau vérifie les réglages. publier reçoit chaque nouvel état, journal chaque message
// (en français, sans lien ni adresse).
func Nouveau(cfg Config, publier func(Etat), journal func(string)) (*Pont, error) {
	if cfg.Dossier == "" {
		return nil, errors.New("dossier d'état absent")
	}
	if !cfg.Cible.IsValid() || !cfg.Cible.IsLoopback() {
		return nil, errors.New("le moteur doit être joint par la boucle locale")
	}
	p := &Pont{cfg: cfg, publier: publier, journal: journal}
	tcp, udp := decalagesTCP, decalagesUDP
	if cfg.Natif {
		tcp, udp = []int{-3}, []int{9}
	}
	for _, d := range tcp {
		p.portsTCP = append(p.portsTCP, cfg.Base+d)
	}
	for _, d := range udp {
		p.portsUDP = append(p.portsUDP, cfg.Base+d)
	}
	for _, port := range append(append([]int{}, p.portsTCP...), p.portsUDP...) {
		if port < 1 || port > 65535 {
			return nil, fmt.Errorf("port de base invalide : %d", cfg.Base)
		}
	}
	p.cfg.Nom = nomReseau(cfg.Nom)
	p.ctx, p.arreter = context.WithCancel(context.Background())
	return p, nil
}

// nomReseau : nom accepté par le réseau (minuscules, chiffres, tirets, 63 caractères au plus)
func nomReseau(nom string) string {
	var b strings.Builder
	for _, r := range strings.ToLower(nom) {
		switch {
		case r >= 'a' && r <= 'z', r >= '0' && r <= '9':
			b.WriteRune(r)
		default:
			b.WriteByte('-')
		}
	}
	n := strings.Trim(b.String(), "-")
	if len(n) > 63 {
		n = strings.TrimRight(n[:63], "-")
	}
	if n == "" {
		return "pc"
	}
	return n
}

// Demarrer lance le nœud et ouvre les ports TCP. Les ports UDP s'ouvrent dès que le nœud a son
// adresse (une écoute UDP du réseau intégré demande l'adresse exacte).
func (p *Pont) Demarrer() error {
	if err := os.MkdirAll(p.cfg.Dossier, 0o700); err != nil {
		return fmt.Errorf("dossier d'état : %w", err)
	}
	p.s = &tsnet.Server{
		Dir:        p.cfg.Dossier,
		Hostname:   p.cfg.Nom,
		ControlURL: p.cfg.ControlURL,
		Store:      p.cfg.Store,
		// Les messages de Tailscale contiennent le lien de connexion et des adresses : aucun
		// n'est gardé. Le pont journalise lui-même ce qui sert.
		Logf:     logger.Discard,
		UserLogf: logger.Discard,
	}
	if err := p.s.Start(); err != nil {
		return fmt.Errorf("démarrage du réseau : %w", err)
	}
	lc, err := p.s.LocalClient()
	if err != nil {
		p.s.Close()
		return fmt.Errorf("démarrage du réseau : %w", err)
	}
	p.lc = lc
	if p.enPause() {
		p.vouloirMarche(false)
		p.journal("accès partout en pause")
	}
	for _, port := range p.portsTCP {
		ln, err := p.s.Listen("tcp", fmt.Sprintf(":%d", port))
		if err != nil {
			p.s.Close()
			return fmt.Errorf("écoute TCP %d : %w", port, err)
		}
		p.mu.Lock()
		p.tcpOuverts++
		p.mu.Unlock()
		go p.relayerTCP(ln, port)
	}
	go p.suivre()
	p.journal("réseau démarré")
	return nil
}

// Arreter ferme le nœud et tous les relais.
func (p *Pont) Arreter() {
	p.arreter()
	if p.s != nil {
		p.s.Close()
	}
}

// suivre : l'état est recalculé à chaque événement du nœud (état, lien, nœud modifié), sans
// interrogation périodique.
func (p *Pont) suivre() {
	for p.ctx.Err() == nil {
		w, err := p.lc.WatchIPNBus(p.ctx, ipn.NotifyInitialState|ipn.NotifyInitialPrefs)
		if err != nil {
			if p.ctx.Err() == nil {
				p.noterErreur(fmt.Errorf("suivi du réseau : %w", err))
				attendre(p.ctx, time.Second)
			}
			continue
		}
		for {
			n, err := w.Next()
			if err != nil {
				break
			}
			if n.State != nil || n.BrowseToURL != nil || n.SelfChange != nil || n.Prefs != nil || n.ErrMessage != nil {
				if n.ErrMessage != nil {
					p.noterErreur(errors.New(*n.ErrMessage))
				}
				p.actualiser()
			}
		}
		w.Close()
	}
}

func attendre(ctx context.Context, d time.Duration) {
	select {
	case <-ctx.Done():
	case <-time.After(d):
	}
}

// actualiser recalcule l'état et le publie s'il a changé. Un seul calcul à la fois : deux états
// ne sont jamais publiés dans le désordre.
func (p *Pont) actualiser() {
	p.calcul.Lock()
	defer p.calcul.Unlock()
	ctx, cancel := context.WithTimeout(p.ctx, 5*time.Second)
	st, err := p.lc.StatusWithoutPeers(ctx)
	cancel()
	if err != nil {
		if p.ctx.Err() == nil {
			p.noterErreur(fmt.Errorf("état du réseau : %w", err))
		}
		return
	}
	e := Etat{Lien: st.AuthURL}
	switch st.BackendState {
	case ipn.NeedsLogin.String():
		e.Etat = "connexion-requise"
	case ipn.NeedsMachineAuth.String():
		e.Etat = "approbation-requise"
	case ipn.Running.String():
		e.Etat = "actif"
	case ipn.Stopped.String():
		if p.enPause() {
			e.Etat = "pause"
		} else {
			e.Etat = "demarrage"
		}
	default:
		e.Etat = "demarrage"
	}
	var ip4 netip.Addr
	if st.Self != nil {
		if u, ok := st.User[st.Self.UserID]; ok {
			e.Compte = u.LoginName
		}
		if st.Self.KeyExpiry != nil {
			e.Expiration = st.Self.KeyExpiry.Unix()
		}
		e.Nom = strings.TrimSuffix(st.Self.DNSName, ".")
		for _, a := range st.Self.TailscaleIPs {
			if a.Is4() {
				ip4 = a
			}
		}
	}
	if e.Etat == "connexion-requise" {
		// Déconnecté : plus de compte ni d'adresse à montrer
		e.Compte, e.Nom, e.Expiration = "", "", 0
		ip4 = netip.Addr{}
	}
	if ip4.IsValid() {
		e.Adresse = ip4.String()
	}
	if e.Etat == "actif" && ip4.IsValid() {
		p.ouvrirUDP(ip4)
	}

	p.mu.Lock()
	if st.Self != nil && e.Etat != "connexion-requise" {
		p.utilisateur = st.Self.UserID
	} else {
		p.utilisateur = 0
	}
	e.Relais = e.Etat == "actif" && p.tcpOuverts == len(p.portsTCP) && len(p.udp) == len(p.portsUDP)
	if e.Relais {
		p.erreur = ""
	}
	e.Erreur = p.erreur
	precedent, premier := p.emis.Etat, !p.dejaEmis
	changement := premier || e != p.emis
	if changement {
		p.emis, p.dejaEmis = e, true
	}
	p.mu.Unlock()
	if changement {
		if premier || e.Etat != precedent {
			p.journal("état : " + e.Etat)
		}
		p.publier(e)
	}
}

func (p *Pont) noterErreur(err error) {
	p.mu.Lock()
	p.erreur = err.Error()
	p.mu.Unlock()
	p.journal("erreur : " + err.Error())
}

func (p *Pont) fichierPause() string { return filepath.Join(p.cfg.Dossier, "pause") }

func (p *Pont) enPause() bool {
	_, err := os.Stat(p.fichierPause())
	return err == nil
}

func (p *Pont) vouloirMarche(marche bool) {
	ctx, cancel := context.WithTimeout(p.ctx, 10*time.Second)
	defer cancel()
	mp := &ipn.MaskedPrefs{Prefs: ipn.Prefs{WantRunning: marche}, WantRunningSet: true}
	if _, err := p.lc.EditPrefs(ctx, mp); err != nil {
		p.noterErreur(fmt.Errorf("réglage du réseau : %w", err))
	}
}

// Pause suspend l'accès partout sans déconnecter le compte (marche : le reprend). Le choix est
// gardé d'un lancement à l'autre.
func (p *Pont) Pause(pause bool) {
	if pause {
		if err := os.WriteFile(p.fichierPause(), []byte("1"), 0o600); err != nil {
			p.noterErreur(fmt.Errorf("pause : %w", err))
			return
		}
		p.vouloirMarche(false)
		p.journal("accès partout en pause")
	} else {
		if err := os.Remove(p.fichierPause()); err != nil && !errors.Is(err, os.ErrNotExist) {
			p.noterErreur(fmt.Errorf("reprise : %w", err))
			return
		}
		p.vouloirMarche(true)
		p.journal("accès partout repris")
	}
	p.actualiser()
}

// Connexion demande un nouveau lien de connexion au compte. Un lien est lié à sa tentative :
// après un échec (mauvais compte), l'ancien lien montre toujours la même erreur. Si aucun
// nouveau lien ne vient en 4 s, la tentative en cours est abandonnée et une autre commence.
// Le lien arrive par l'état publié.
func (p *Pont) Connexion() {
	if p.etatActuel() == "actif" {
		return // déjà connecté ; prolonger passe par Prolonger
	}
	ancien := p.lienActuel()
	p.demarrerConnexion(true)
	if p.attendreLien(4*time.Second, ancien, true) {
		return
	}
	p.journal("lien inchangé : nouvelle tentative de connexion")
	ctx, cancel := context.WithTimeout(p.ctx, 5*time.Second)
	if err := p.lc.Logout(ctx); err != nil {
		p.journal("abandon de la tentative : " + err.Error())
	}
	cancel()
	p.demarrerConnexion(true)
	if !p.attendreLien(8*time.Second, "", true) {
		p.noterErreur(errors.New("aucun lien de connexion reçu"))
		p.actualiser()
	}
}

// Prolonger renouvelle la connexion avant son expiration, comme « tailscale up
// --force-reauth » : le nœud reste actif jusqu'à la confirmation sur le lien publié.
func (p *Pont) Prolonger() {
	if p.etatActuel() != "actif" {
		p.noterErreur(errors.New("prolongation impossible : réseau inactif"))
		p.actualiser()
		return
	}
	p.demarrerConnexion(false)
	if !p.attendreLien(12*time.Second, "", false) {
		p.noterErreur(errors.New("aucun lien de prolongation reçu"))
		p.actualiser()
	}
}

// Deconnexion déconnecte le compte : l'accès partout s'arrête jusqu'à une nouvelle connexion.
func (p *Pont) Deconnexion() {
	ctx, cancel := context.WithTimeout(p.ctx, 10*time.Second)
	defer cancel()
	if err := p.lc.Logout(ctx); err != nil {
		p.noterErreur(fmt.Errorf("déconnexion : %w", err))
		return
	}
	// Plus de compte : une pause n'a plus de sens, elle ne revient pas à la connexion suivante
	if err := os.Remove(p.fichierPause()); err != nil && !errors.Is(err, os.ErrNotExist) {
		p.noterErreur(fmt.Errorf("déconnexion : %w", err))
	}
	p.journal("compte déconnecté")
	p.actualiser()
}

// demarrerConnexion lance une connexion au compte (neuve : nœud relancé avec ses réglages
// complets, comme « tailscale up » ; sinon, prolongation d'un nœud actif, sans coupure).
// Une déconnexion repart de réglages neufs : sans la relance, le nœud perdait son nom et se
// connectait au serveur de coordination par défaut (constaté dans les essais).
func (p *Pont) demarrerConnexion(neuve bool) {
	if neuve {
		// Se connecter, c'est vouloir l'accès partout : une pause choisie avant ne tient plus
		if err := os.Remove(p.fichierPause()); err != nil && !errors.Is(err, os.ErrNotExist) {
			p.noterErreur(fmt.Errorf("connexion : %w", err))
		}
		reglages := ipn.NewPrefs()
		reglages.Hostname = p.cfg.Nom
		reglages.WantRunning = true
		reglages.ControlURL = p.cfg.ControlURL
		if reglages.ControlURL == "" {
			reglages.ControlURL = ipn.DefaultControlURL
		}
		reglages.RunWebClient = false
		ctx, cancel := context.WithTimeout(p.ctx, 10*time.Second)
		err := p.lc.Start(ctx, ipn.Options{UpdatePrefs: reglages})
		cancel()
		if err != nil {
			p.noterErreur(fmt.Errorf("connexion : %w", err))
			return
		}
	}
	ctx, cancel := context.WithTimeout(p.ctx, 5*time.Second)
	defer cancel()
	if err := p.lc.StartLoginInteractive(ctx); err != nil {
		p.journal("connexion : " + err.Error())
	}
}

// attendreLien : vrai dès qu'un lien différent de `different` existe, ou, si accepterActif, que
// le nœud est actif sans lien en attente (connexion faite entre-temps)
func (p *Pont) attendreLien(d time.Duration, different string, accepterActif bool) bool {
	ctx, cancel := context.WithTimeout(p.ctx, d)
	defer cancel()
	for ctx.Err() == nil {
		st, err := p.lc.StatusWithoutPeers(ctx)
		if err == nil {
			lienNeuf := st.AuthURL != "" && st.AuthURL != different
			actif := accepterActif && st.AuthURL == "" && st.BackendState == ipn.Running.String()
			if lienNeuf || actif {
				p.actualiser()
				return true
			}
		}
		attendre(ctx, 200*time.Millisecond)
	}
	return false
}

func (p *Pont) lienActuel() string {
	p.mu.Lock()
	defer p.mu.Unlock()
	return p.emis.Lien
}

func (p *Pont) etatActuel() string {
	p.mu.Lock()
	defer p.mu.Unlock()
	return p.emis.Etat
}
