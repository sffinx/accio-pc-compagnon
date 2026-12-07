package main

// Essais du pont, sans compte ni réseau extérieur : un serveur de coordination et un relais DERP
// de test locaux, un faux moteur (écho TCP et UDP sur la boucle locale), et un nœud « iphone »
// qui passe par le pont comme l'appli iPhone.
//
//	go test -tags ts_omit_logtail -v

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"math/rand/v2"
	"net"
	"net/http/httptest"
	"net/netip"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"

	"tailscale.com/feature/buildfeatures"
	"tailscale.com/ipn/store/mem"
	"tailscale.com/net/netns"
	"tailscale.com/tailcfg"
	"tailscale.com/tsnet"
	"tailscale.com/tstest/integration"
	"tailscale.com/tstest/integration/testcontrol"
	"tailscale.com/types/logger"
)

func TestSansEnvoiJournaux(t *testing.T) {
	if buildfeatures.HasLogTail {
		t.Fatal("envoi des journaux à Tailscale compilé : il faut -tags ts_omit_logtail")
	}
}

func TestNomReseau(t *testing.T) {
	cas := map[string]string{
		"BUREAU":                       "bureau",
		"Bureau de Léa":                "bureau-de-l-a",
		"--":                           "pc",
		"":                             "pc",
		strings.Repeat("a", 70):        strings.Repeat("a", 63),
		"pc_salon.maison":              "pc-salon-maison",
		strings.Repeat("a", 62) + "-b": strings.Repeat("a", 62),
	}
	for entree, attendu := range cas {
		if obtenu := nomReseau(entree); obtenu != attendu {
			t.Errorf("nomReseau(%q) = %q, attendu %q", entree, obtenu, attendu)
		}
	}
}

func TestReglagesRefuses(t *testing.T) {
	rien := func(Etat) {}
	muet := func(string) {}
	if _, err := Nouveau(Config{Dossier: t.TempDir(), Base: 48989, Cible: netip.MustParseAddr("192.0.2.10")}, rien, muet); err == nil {
		t.Error("moteur hors de la boucle locale accepté")
	}
	if _, err := Nouveau(Config{Dossier: t.TempDir(), Base: 65530, Cible: netip.MustParseAddr("127.0.0.1")}, rien, muet); err == nil {
		t.Error("port hors limites accepté")
	}
	if _, err := Nouveau(Config{Base: 48989, Cible: netip.MustParseAddr("127.0.0.1")}, rien, muet); err == nil {
		t.Error("dossier d'état absent accepté")
	}
}

// --- Relais ---

func TestRelaisMemeCompte(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Minute)
	defer cancel()
	controle := demarrerControle(t, true, false)
	moteur := demarrerFauxMoteur(t)
	essai := demarrerPont(t, controle.HTTPTestServer.URL, moteur.base, false, false)
	e := essai.attendre(t, func(e Etat) bool { return e.Etat == "actif" && e.Relais }, time.Minute)
	if !strings.HasPrefix(e.Nom, "pc-de-test") || e.Adresse == "" || e.Erreur != "" {
		t.Fatalf("état inattendu : %+v", e)
	}
	ipPC := netip.MustParseAddr(e.Adresse)
	tel := demarrerNoeud(t, ctx, controle.HTTPTestServer.URL, "iphone")

	for _, d := range decalagesTCP {
		port := moteur.base + d
		message := fmt.Sprintf("bonjour %d", port)
		if r := echangeTCP(ctx, tel, ipPC, port, message); r != message {
			t.Errorf("TCP %d : réponse %q, attendu %q", port, r, message)
		}
	}
	for _, d := range decalagesUDP {
		port := moteur.base + d
		message := fmt.Sprintf("image %d", port)
		if r := echangeUDP(ctx, tel, ipPC, port, message, 10*time.Second); r != message {
			t.Errorf("UDP %d : réponse %q, attendu %q", port, r, message)
		}
	}
	// L'administration du moteur écoute (base + 1) mais n'est pas relayée
	if r := echangeTCP(ctx, tel, ipPC, moteur.base+1, "admin"); r != "" {
		t.Errorf("administration du moteur joignable par le réseau : %q", r)
	}
	if n := moteur.connexionsAdmin(); n != 0 {
		t.Errorf("administration du moteur atteinte %d fois", n)
	}
	for _, s := range moteur.sourcesVues() {
		if !s.IsLoopback() {
			t.Errorf("le moteur voit une source hors boucle locale : %v", s)
		}
	}
	essai.verifierJournal(t)
}

func TestRelaisNatif(t *testing.T) {
	for _, memeCompte := range []bool{true, false} {
		t.Run(fmt.Sprintf("même-compte-%t", memeCompte), func(t *testing.T) {
			ctx, cancel := context.WithTimeout(context.Background(), 2*time.Minute)
			defer cancel()
			controle := demarrerControle(t, memeCompte, false)
			moteur := demarrerFauxMoteur(t)
			essai := demarrerPont(t, controle.HTTPTestServer.URL, moteur.base, false, true)
			e := essai.attendre(t, func(e Etat) bool { return e.Etat == "actif" && e.Relais }, time.Minute)
			ip := netip.MustParseAddr(e.Adresse)
			tel := demarrerNoeud(t, ctx, controle.HTTPTestServer.URL, "iphone-natif")
			attendu := ""
			if memeCompte {
				attendu = "canal Accio"
			}
			if r := echangeTCP(ctx, tel, ip, moteur.base-3, "canal Accio"); r != attendu {
				t.Fatalf("canal Accio : reçu %q, attendu %q", r, attendu)
			}
			if memeCompte {
				attendu = "paquet natif"
			}
			if r := echangeUDP(ctx, tel, ip, moteur.base+9, "paquet natif", 3*time.Second); r != attendu {
				t.Fatalf("transport natif : reçu %q, attendu %q", r, attendu)
			}
			for _, d := range []int{-5, 0, 1, 21} {
				if r := echangeTCP(ctx, tel, ip, moteur.base+d, "interdit"); r != "" {
					t.Errorf("TCP historique ou administratif relayé : décalage %d", d)
				}
			}
			for _, d := range []int{10, 11, 13} {
				if r := echangeUDP(ctx, tel, ip, moteur.base+d, "interdit", 500*time.Millisecond); r != "" {
					t.Errorf("UDP historique relayé : décalage %d", d)
				}
			}
			if moteur.connexionsAdmin() != 0 {
				t.Error("administration atteinte")
			}
			if !memeCompte && moteur.connexions() != 0 {
				t.Error("appareil étranger relayé")
			}
			if memeCompte {
				essai.p.Pause(true)
				essai.attendre(t, func(e Etat) bool { return e.Etat == "pause" }, 20*time.Second)
				essai.p.Pause(false)
				essai.attendre(t, func(e Etat) bool { return e.Etat == "actif" && e.Relais }, time.Minute)
				if r := echangeUDP(ctx, tel, ip, moteur.base+9, "après reprise", 10*time.Second); r != "après reprise" {
					t.Errorf("reprise native : %q", r)
				}
			}
			essai.verifierJournal(t)
		})
	}
}

func TestAutreCompteRefuse(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Minute)
	defer cancel()
	controle := demarrerControle(t, false, false) // un compte par nœud
	moteur := demarrerFauxMoteur(t)
	essai := demarrerPont(t, controle.HTTPTestServer.URL, moteur.base, false, false)
	e := essai.attendre(t, func(e Etat) bool { return e.Etat == "actif" && e.Relais }, time.Minute)
	ipPC := netip.MustParseAddr(e.Adresse)
	tel := demarrerNoeud(t, ctx, controle.HTTPTestServer.URL, "iphone-autre-compte")

	if r := echangeTCP(ctx, tel, ipPC, moteur.base, "bonjour"); r != "" {
		t.Errorf("TCP : appareil d'un autre compte relayé (%q)", r)
	}
	if r := echangeUDP(ctx, tel, ipPC, moteur.base+9, "image", 3*time.Second); r != "" {
		t.Errorf("UDP : appareil d'un autre compte relayé (%q)", r)
	}
	if n := moteur.connexions(); n != 0 {
		t.Errorf("le moteur a reçu %d connexions d'un autre compte", n)
	}
	if !essai.journalContient("autre compte refusé") {
		t.Error("refus absent du journal")
	}
	essai.verifierJournal(t)
}

func TestAutresComptesAcceptes(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Minute)
	defer cancel()
	controle := demarrerControle(t, false, false)
	moteur := demarrerFauxMoteur(t)
	essai := demarrerPont(t, controle.HTTPTestServer.URL, moteur.base, true, false)
	e := essai.attendre(t, func(e Etat) bool { return e.Etat == "actif" && e.Relais }, time.Minute)
	tel := demarrerNoeud(t, ctx, controle.HTTPTestServer.URL, "iphone-invite")
	if r := echangeTCP(ctx, tel, netip.MustParseAddr(e.Adresse), moteur.base, "bonjour"); r != "bonjour" {
		t.Errorf("-autres-comptes : réponse %q", r)
	}
}

// --- Pause, connexion, déconnexion ---

func TestPauseReprise(t *testing.T) {
	controle := demarrerControle(t, true, false)
	moteur := demarrerFauxMoteur(t)
	essai := demarrerPont(t, controle.HTTPTestServer.URL, moteur.base, false, false)
	essai.attendre(t, func(e Etat) bool { return e.Etat == "actif" && e.Relais }, time.Minute)

	essai.p.Pause(true)
	e := essai.attendre(t, func(e Etat) bool { return e.Etat == "pause" }, 30*time.Second)
	if e.Relais {
		t.Error("relais annoncé pendant la pause")
	}
	if _, err := os.Stat(filepath.Join(essai.dossier, "pause")); err != nil {
		t.Error("pause non gardée pour le prochain lancement")
	}
	essai.p.Pause(false)
	essai.attendre(t, func(e Etat) bool { return e.Etat == "actif" && e.Relais }, 30*time.Second)
	if _, err := os.Stat(filepath.Join(essai.dossier, "pause")); err == nil {
		t.Error("fichier de pause resté après la reprise")
	}
}

func TestConnexionAuCompte(t *testing.T) {
	controle := demarrerControle(t, true, true) // connexion à confirmer, comme un vrai compte
	moteur := demarrerFauxMoteur(t)
	essai := demarrerPont(t, controle.HTTPTestServer.URL, moteur.base, false, false)
	e := essai.attendre(t, func(e Etat) bool { return e.Etat == "connexion-requise" && e.Lien != "" }, time.Minute)
	if e.Relais || e.Compte != "" || e.Adresse != "" {
		t.Errorf("état avant connexion : %+v", e)
	}
	lien := e.Lien
	if !controle.CompleteAuth(lien) {
		t.Fatal("lien de connexion refusé par le serveur de coordination")
	}
	e = essai.attendre(t, func(e Etat) bool { return e.Etat == "actif" && e.Relais }, time.Minute)
	if e.Lien != "" || e.Compte == "" {
		t.Errorf("état après connexion : %+v", e)
	}
	if essai.journalContient(lien) || essai.journalContient("http") {
		t.Error("le lien de connexion est dans le journal")
	}

	essai.p.Deconnexion()
	e = essai.attendre(t, func(e Etat) bool { return e.Etat == "connexion-requise" }, 30*time.Second)
	if e.Relais || e.Compte != "" || e.Adresse != "" {
		t.Errorf("état après déconnexion : %+v", e)
	}
	// « connexion » donne un lien neuf : un lien déjà publié peut être remplacé (et ne vaut plus).
	// C'est le dernier publié qui compte.
	essai.p.Connexion()
	nouveau := essai.p.lienActuel()
	if nouveau == "" || nouveau == lien {
		t.Fatalf("pas de lien neuf après déconnexion (%q)", nouveau)
	}
	// Après une déconnexion, Tailscale repart de réglages neufs : le pont doit garder son serveur
	// de coordination (ici celui de l'essai, jamais celui d'Internet) et le nom du PC
	if !strings.HasPrefix(nouveau, controle.HTTPTestServer.URL+"/") {
		t.Fatal("après déconnexion, le lien vient d'un autre serveur de coordination")
	}
	if !controle.CompleteAuth(nouveau) {
		t.Fatal("nouveau lien refusé")
	}
	e = essai.attendre(t, func(e Etat) bool { return e.Etat == "actif" && e.Relais }, time.Minute)
	if !strings.HasPrefix(e.Nom, "pc-de-test") {
		t.Errorf("nom du PC perdu après reconnexion : %q", e.Nom)
	}
	essai.verifierJournal(t)
}

// --- Banc d'essai ---

func demarrerControle(t *testing.T, memeCompte, connexionRequise bool) *testcontrol.Server {
	t.Helper()
	netns.SetEnabled(false)
	t.Cleanup(func() { netns.SetEnabled(true) })
	derpMap := integration.RunDERPAndSTUN(t, logger.Discard, "127.0.0.1")
	c := &testcontrol.Server{
		DERPMap:          derpMap,
		DNSConfig:        &tailcfg.DNSConfig{Proxied: true},
		MagicDNSDomain:   "tail-scale.ts.net",
		AllNodesSameUser: memeCompte,
		RequireAuth:      connexionRequise,
		Logf:             logger.Discard,
	}
	c.HTTPTestServer = httptest.NewUnstartedServer(c)
	c.HTTPTestServer.Start()
	t.Cleanup(c.HTTPTestServer.Close)
	return c
}

func demarrerNoeud(t *testing.T, ctx context.Context, controlURL, nom string) *tsnet.Server {
	t.Helper()
	s := &tsnet.Server{
		Dir:        filepath.Join(t.TempDir(), nom),
		ControlURL: controlURL,
		Hostname:   nom,
		Store:      new(mem.Store),
		Ephemeral:  true,
		Logf:       logger.Discard,
		UserLogf:   logger.Discard,
	}
	t.Cleanup(func() { s.Close() })
	if _, err := s.Up(ctx); err != nil {
		t.Fatal(err)
	}
	return s
}

type essaiPont struct {
	p       *Pont
	dossier string
	etats   chan Etat
	mu      sync.Mutex
	journal []string
}

func demarrerPont(t *testing.T, controlURL string, base int, autresComptes, natif bool) *essaiPont {
	t.Helper()
	e := &essaiPont{dossier: t.TempDir(), etats: make(chan Etat, 256)}
	p, err := Nouveau(Config{
		Dossier:       e.dossier,
		Nom:           "PC de test",
		Base:          base,
		Cible:         netip.MustParseAddr("127.0.0.1"),
		AutresComptes: autresComptes,
		Natif:         natif,
		ControlURL:    controlURL,
	}, func(et Etat) { e.etats <- et }, func(m string) {
		e.mu.Lock()
		e.journal = append(e.journal, m)
		e.mu.Unlock()
	})
	if err != nil {
		t.Fatal(err)
	}
	if err := p.Demarrer(); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(p.Arreter)
	e.p = p
	return e
}

func (e *essaiPont) attendre(t *testing.T, ok func(Etat) bool, delai time.Duration) Etat {
	t.Helper()
	fin := time.After(delai)
	var dernier Etat
	for {
		select {
		case et := <-e.etats:
			dernier = et
			if ok(et) {
				return et
			}
		case <-fin:
			t.Fatalf("état attendu non atteint ; dernier : %+v ; journal : %q", dernier, e.lignes())
		}
	}
}

func (e *essaiPont) lignes() []string {
	e.mu.Lock()
	defer e.mu.Unlock()
	return append([]string(nil), e.journal...)
}

func (e *essaiPont) journalContient(texte string) bool {
	for _, l := range e.lignes() {
		if strings.Contains(l, texte) {
			return true
		}
	}
	return false
}

// verifierJournal : ni lien, ni adresse du réseau dans le journal
func (e *essaiPont) verifierJournal(t *testing.T) {
	t.Helper()
	for _, l := range e.lignes() {
		if strings.Contains(l, "http") || strings.Contains(l, "100.") || strings.Contains(l, "fd7a:") {
			t.Errorf("journal avec lien ou adresse : %q", l)
		}
	}
}

func echangeTCP(ctx context.Context, tel *tsnet.Server, ip netip.Addr, port int, message string) string {
	dctx, cancel := context.WithTimeout(ctx, 5*time.Second)
	defer cancel()
	c, err := tel.Dial(dctx, "tcp", netip.AddrPortFrom(ip, uint16(port)).String())
	if err != nil {
		return ""
	}
	defer c.Close()
	_ = c.SetDeadline(time.Now().Add(5 * time.Second))
	if _, err := io.WriteString(c, message); err != nil {
		return ""
	}
	b := make([]byte, len(message))
	if _, err := io.ReadFull(c, b); err != nil {
		return ""
	}
	return string(b)
}

// echangeUDP renvoie le message jusqu'à une réponse (les premiers paquets peuvent se perdre le
// temps que le chemin s'établisse)
func echangeUDP(ctx context.Context, tel *tsnet.Server, ip netip.Addr, port int, message string, delai time.Duration) string {
	dctx, cancel := context.WithTimeout(ctx, 5*time.Second)
	defer cancel()
	c, err := tel.Dial(dctx, "udp", netip.AddrPortFrom(ip, uint16(port)).String())
	if err != nil {
		return ""
	}
	defer c.Close()
	fin := time.Now().Add(delai)
	b := make([]byte, 1500)
	for time.Now().Before(fin) {
		if _, err := c.Write([]byte(message)); err != nil {
			return ""
		}
		_ = c.SetReadDeadline(time.Now().Add(500 * time.Millisecond))
		n, err := c.Read(b)
		if err == nil {
			return string(b[:n])
		}
	}
	return ""
}

// --- Faux moteur : écho TCP et UDP sur la boucle locale ---

type fauxMoteur struct {
	base    int
	mu      sync.Mutex
	sources []netip.Addr
	admin   int
}

func demarrerFauxMoteur(t *testing.T) *fauxMoteur {
	t.Helper()
	for range 50 {
		m := &fauxMoteur{base: 20000 + rand.IntN(30000)}
		var ouverts []io.Closer
		ok := true
		for _, d := range append(append([]int{}, decalagesTCP...), 1) {
			ln, err := net.Listen("tcp", fmt.Sprintf("127.0.0.1:%d", m.base+d))
			if err != nil {
				ok = false
				break
			}
			ouverts = append(ouverts, ln)
			go m.echoTCP(ln, d == 1)
		}
		for _, d := range decalagesUDP {
			if !ok {
				break
			}
			pc, err := net.ListenPacket("udp", fmt.Sprintf("127.0.0.1:%d", m.base+d))
			if err != nil {
				ok = false
				break
			}
			ouverts = append(ouverts, pc)
			go m.echoUDP(pc)
		}
		t.Cleanup(func() {
			for _, c := range ouverts {
				c.Close()
			}
		})
		if ok {
			return m
		}
	}
	t.Fatal("aucune plage de ports libre pour le faux moteur")
	return nil
}

func (m *fauxMoteur) noter(a net.Addr, admin bool) {
	ap, err := netip.ParseAddrPort(a.String())
	m.mu.Lock()
	defer m.mu.Unlock()
	if err == nil {
		m.sources = append(m.sources, ap.Addr())
	}
	if admin {
		m.admin++
	}
}

func (m *fauxMoteur) sourcesVues() []netip.Addr {
	m.mu.Lock()
	defer m.mu.Unlock()
	return append([]netip.Addr(nil), m.sources...)
}

func (m *fauxMoteur) connexions() int {
	m.mu.Lock()
	defer m.mu.Unlock()
	return len(m.sources)
}

func (m *fauxMoteur) connexionsAdmin() int {
	m.mu.Lock()
	defer m.mu.Unlock()
	return m.admin
}

func (m *fauxMoteur) echoTCP(ln net.Listener, admin bool) {
	for {
		c, err := ln.Accept()
		if err != nil {
			return
		}
		m.noter(c.RemoteAddr(), admin)
		go func() {
			defer c.Close()
			_, _ = io.Copy(c, c)
		}()
	}
}

func (m *fauxMoteur) echoUDP(pc net.PacketConn) {
	b := make([]byte, 65535)
	for {
		n, a, err := pc.ReadFrom(b)
		if err != nil {
			return
		}
		m.noter(a, false)
		_, _ = pc.WriteTo(bytes.Clone(b[:n]), a)
	}
}

// --- L'exécutable, lancé comme le service le lance ---

func TestProcessus(t *testing.T) {
	if testing.Short() {
		t.Skip("compile l'exécutable")
	}
	exe := filepath.Join(t.TempDir(), "accio-pc-reseau.exe")
	compiler := exec.Command("go", "build", "-tags", "ts_omit_logtail", "-o", exe, ".")
	if sortie, err := compiler.CombinedOutput(); err != nil {
		t.Fatalf("compilation : %v\n%s", err, sortie)
	}
	for _, natif := range []bool{false, true} {
		t.Run(fmt.Sprintf("natif-%t", natif), func(t *testing.T) {
			testerProcessus(t, exe, natif)
		})
	}
}

func testerProcessus(t *testing.T, exe string, natif bool) {
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Minute)
	defer cancel()
	controle := demarrerControle(t, true, false)
	moteur := demarrerFauxMoteur(t)
	dossier := t.TempDir()
	cmd := exec.Command(exe, "-dossier", dossier, "-nom", "PC de test", "-base", fmt.Sprint(moteur.base),
		"-controle", controle.HTTPTestServer.URL)
	if natif {
		cmd.Args = append(cmd.Args, "-natif")
	}
	entree, err := cmd.StdinPipe()
	if err != nil {
		t.Fatal(err)
	}
	sortie, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	var erreurs bytes.Buffer
	cmd.Stderr = &erreurs
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = cmd.Process.Kill() })

	etats := make(chan Etat, 64)
	go func() {
		lecteur := json.NewDecoder(sortie)
		for {
			var e Etat
			if err := lecteur.Decode(&e); err != nil {
				close(etats)
				return
			}
			etats <- e
		}
	}()
	attendre := func(ok func(Etat) bool) Etat {
		t.Helper()
		fin := time.After(time.Minute)
		for {
			select {
			case e, ouvert := <-etats:
				if !ouvert {
					t.Fatalf("sortie fermée ; journal :\n%s", erreurs.String())
				}
				if ok(e) {
					return e
				}
			case <-fin:
				t.Fatalf("état attendu non atteint ; journal :\n%s", erreurs.String())
			}
		}
	}
	e := attendre(func(e Etat) bool { return e.Etat == "actif" && e.Relais })
	ip := netip.MustParseAddr(e.Adresse)
	tel := demarrerNoeud(t, ctx, controle.HTTPTestServer.URL, "iphone-processus")
	if r := echangeTCP(ctx, tel, ip, moteur.base-3, "canal Accio"); r != "canal Accio" {
		t.Fatalf("canal du processus : %q", r)
	}
	if r := echangeUDP(ctx, tel, ip, moteur.base+9, "média", 10*time.Second); r != "média" {
		t.Fatalf("média du processus : %q", r)
	}
	attendu := "historique"
	if natif {
		attendu = ""
	}
	if r := echangeTCP(ctx, tel, ip, moteur.base, "historique"); r != attendu {
		t.Fatalf("sélection du transport : %q, attendu %q", r, attendu)
	}
	if r := echangeTCP(ctx, tel, ip, moteur.base+1, "administration"); r != "" {
		t.Fatal("administration relayée par le processus")
	}
	_, _ = io.WriteString(entree, "pause\n")
	attendre(func(e Etat) bool { return e.Etat == "pause" })
	_, _ = io.WriteString(entree, "reprise\n")
	attendre(func(e Etat) bool { return e.Etat == "actif" && e.Relais })
	if r := echangeUDP(ctx, tel, ip, moteur.base+9, "reprise", 10*time.Second); r != "reprise" {
		t.Fatalf("média après reprise du processus : %q", r)
	}

	// Fin de l'entrée (service arrêté) : le pont s'arrête seul
	entree.Close()
	fini := make(chan error, 1)
	go func() { fini <- cmd.Wait() }()
	select {
	case err := <-fini:
		if err != nil {
			t.Errorf("arrêt : %v", err)
		}
	case <-time.After(15 * time.Second):
		t.Fatal("le pont ne s'arrête pas à la fin de son entrée")
	}
	journal := erreurs.String()
	if strings.Contains(journal, "http") || strings.Contains(journal, "100.") {
		t.Errorf("journal avec lien ou adresse :\n%s", journal)
	}
	if !strings.Contains(journal, "arrêté (entrée fermée)") {
		t.Errorf("arrêt absent du journal :\n%s", journal)
	}
}
