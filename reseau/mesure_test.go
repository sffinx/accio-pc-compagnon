package reseau

// Coût du relais UDP par Tailscale intégré (tsnet), au débit d'une session.
//
// Deux nœuds dans ce processus (« pc » et « iphone »), un serveur de coordination et un relais
// DERP de test, locaux : aucun compte, aucun réseau extérieur. Un faux moteur de streaming envoie
// des paquets de 1040 octets (taille des paquets vidéo de Moonlight hors réseau local) au relais du
// PC, qui les passe au nœud « iphone » par Tailscale, comme le compagnon le fera vers l'iPhone.
//
// Mesuré à 15, 30, 60 et 100 Mb/s : débit reçu, pertes, temps CPU du processus. Le temps CPU
// compte les DEUX bouts (chiffrement et pile réseau du PC et de l'« iphone ») : c'est un majorant
// du coût côté PC. Une première passe sans Tailscale (moteur vers récepteur local) mesure le coût
// du banc lui-même, retiré du résultat.
//
// Lancer : go test -run TestCoutRelaisUDP -v -timeout 10m (le résultat va aussi dans sortie/).

import (
	"context"
	"encoding/binary"
	"encoding/json"
	"fmt"
	"net"
	"net/http/httptest"
	"net/netip"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"tailscale.com/ipn/store/mem"
	"tailscale.com/net/netns"
	"tailscale.com/tailcfg"
	"tailscale.com/tsnet"
	"tailscale.com/tstest/integration"
	"tailscale.com/tstest/integration/testcontrol"
	"tailscale.com/types/logger"
)

const (
	taillePaquet = 1040
	dureeMesure  = 8 * time.Second
	portVideo    = 47998
)

type resultat struct {
	Voie          string  `json:"voie"`
	DebitDemande  float64 `json:"debit_demande_mbps"`
	DebitRecu     float64 `json:"debit_recu_mbps"`
	PertesPct     float64 `json:"pertes_pct"`
	CPUCoeurPct   float64 `json:"cpu_pct_d_un_coeur"`
	CPUNetPct     float64 `json:"cpu_tailscale_pct_d_un_coeur,omitempty"`
	CPUMachinePct float64 `json:"cpu_pct_de_la_machine"`
}

func TestCoutRelaisUDP(t *testing.T) {
	if testing.Short() {
		t.Skip("mesure longue")
	}
	ctx, cancel := context.WithTimeout(context.Background(), 8*time.Minute)
	defer cancel()

	controlURL := demarrerControle(t)
	pc, ipPC := demarrerNoeud(t, ctx, controlURL, "pc")
	tel, _ := demarrerNoeud(t, ctx, controlURL, "iphone")

	// Liaison directe attendue (même machine) : sinon le relais DERP fausserait la mesure
	lc, err := tel.LocalClient()
	if err != nil {
		t.Fatal(err)
	}
	direct := false
	for i := 0; i < 30 && !direct; i++ {
		res, err := lc.Ping(ctx, ipPC, tailcfg.PingDisco)
		if err == nil && res.Endpoint != "" {
			direct = true
			t.Logf("liaison directe : %s, %.2f ms", res.Endpoint, res.LatencySeconds*1000)
			break
		}
		time.Sleep(300 * time.Millisecond)
	}
	if !direct {
		t.Logf("pas de liaison directe : mesure par le relais DERP de test")
	}

	var ms runtime.MemStats
	runtime.ReadMemStats(&ms)
	t.Logf("mémoire Go après démarrage des deux nœuds : %.1f Mo (tas %.1f Mo)", float64(ms.Sys)/1e6, float64(ms.HeapAlloc)/1e6)

	var resultats []resultat
	for _, mbps := range []float64{15, 30, 60, 100} {
		base := mesurerLocal(t, mbps)
		par := mesurerTailscale(t, ctx, pc, tel, ipPC, mbps)
		par.CPUNetPct = par.CPUCoeurPct - base.CPUCoeurPct
		resultats = append(resultats, base, par)
	}

	var sb strings.Builder
	fmt.Fprintf(&sb, "\n%-10s %8s %8s %7s %10s %12s %10s\n", "voie", "demandé", "reçu", "pertes", "CPU 1 cœur", "dont relais", "machine")
	for _, r := range resultats {
		relais := ""
		if r.Voie == "tailscale" {
			relais = fmt.Sprintf("%.1f %%", r.CPUNetPct)
		}
		fmt.Fprintf(&sb, "%-10s %6.0f Mb %6.1f Mb %6.2f %% %8.1f %% %12s %8.1f %%\n",
			r.Voie, r.DebitDemande, r.DebitRecu, r.PertesPct, r.CPUCoeurPct, relais, r.CPUMachinePct)
	}
	fmt.Fprintf(&sb, "%d cœurs logiques, %s %s/%s, liaison directe : %v\n", runtime.NumCPU(), runtime.Version(), runtime.GOOS, runtime.GOARCH, direct)
	t.Log(sb.String())

	if err := os.MkdirAll("sortie", 0o755); err == nil {
		b, _ := json.MarshalIndent(map[string]any{
			"coeurs": runtime.NumCPU(), "go": runtime.Version(), "direct": direct, "mesures": resultats,
		}, "", "  ")
		_ = os.WriteFile(filepath.Join("sortie", "mesure-relais.json"), b, 0o644)
		_ = os.WriteFile(filepath.Join("sortie", "mesure-relais.txt"), []byte(sb.String()), 0o644)
	}
}

// --- Banc sans Tailscale : moteur vers un récepteur local, pour retirer le coût du banc ---

func mesurerLocal(t *testing.T, mbps float64) resultat {
	rec, err := net.ListenUDP("udp", &net.UDPAddr{IP: net.IPv4(127, 0, 0, 1)})
	if err != nil {
		t.Fatal(err)
	}
	defer rec.Close()
	env, err := net.DialUDP("udp", nil, rec.LocalAddr().(*net.UDPAddr))
	if err != nil {
		t.Fatal(err)
	}
	defer env.Close()
	return mesurer(t, "local", mbps, func(p []byte) { _, _ = env.Write(p) }, rec)
}

// --- Par Tailscale : moteur → relais du PC → Tailscale → « iphone » ---

func mesurerTailscale(t *testing.T, ctx context.Context, pc, tel *tsnet.Server, ipPC netip.Addr, mbps float64) resultat {
	// Faux moteur : attend le premier paquet du relais (l'adresse du client), puis envoie le flux
	moteur, err := net.ListenUDP("udp", &net.UDPAddr{IP: net.IPv4(127, 0, 0, 1)})
	if err != nil {
		t.Fatal(err)
	}
	defer moteur.Close()

	arret, err := relaisPC(pc, ipPC, portVideo, moteur.LocalAddr().(*net.UDPAddr))
	if err != nil {
		t.Fatal(err)
	}
	defer arret()

	// L'« iphone » se signale au PC (comme le client Moonlight), puis reçoit la vidéo
	conn, err := tel.Dial(ctx, "udp", netip.AddrPortFrom(ipPC, portVideo).String())
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	var client *net.UDPAddr
	tampon := make([]byte, 2048)
	for i := 0; i < 50 && client == nil; i++ {
		_, _ = conn.Write([]byte("bonjour"))
		_ = moteur.SetReadDeadline(time.Now().Add(200 * time.Millisecond))
		if _, a, err := moteur.ReadFromUDP(tampon); err == nil {
			client = a
		}
	}
	if client == nil {
		t.Fatal("le relais du PC n'a rien transmis au moteur")
	}
	_ = moteur.SetReadDeadline(time.Time{})
	return mesurer(t, "tailscale", mbps, func(p []byte) { _, _ = moteur.WriteToUDP(p, client) }, conn)
}

// Relais du PC : ce que l'iPhone envoie au port Tailscale du PC part vers le moteur local, et la
// réponse du moteur revient à l'iPhone. Un socket local par adresse d'iPhone, comme un petit NAT
// (le miroir du pont de l'appli iPhone).
func relaisPC(pc *tsnet.Server, ip netip.Addr, port uint16, moteur *net.UDPAddr) (func(), error) {
	ln, err := pc.ListenPacket("udp", netip.AddrPortFrom(ip, port).String())
	if err != nil {
		return nil, err
	}
	var mu sync.Mutex
	sessions := map[string]*net.UDPConn{}
	go func() {
		b := make([]byte, 65535)
		for {
			n, de, err := ln.ReadFrom(b)
			if err != nil {
				return
			}
			mu.Lock()
			s := sessions[de.String()]
			if s == nil {
				s, err = net.DialUDP("udp", nil, moteur)
				if err != nil {
					mu.Unlock()
					continue
				}
				sessions[de.String()] = s
				go func(s *net.UDPConn, vers net.Addr) {
					r := make([]byte, 65535)
					for {
						n, err := s.Read(r)
						if err != nil {
							return
						}
						_, _ = ln.WriteTo(r[:n], vers)
					}
				}(s, de)
			}
			mu.Unlock()
			_, _ = s.Write(b[:n])
		}
	}()
	return func() {
		ln.Close()
		mu.Lock()
		for _, s := range sessions {
			s.Close()
		}
		mu.Unlock()
	}, nil
}

// --- Mesure commune : envoi cadencé toutes les millisecondes, réception comptée par numéro ---

type lecteur interface {
	Read([]byte) (int, error)
	SetReadDeadline(time.Time) error
}

func mesurer(t *testing.T, voie string, mbps float64, envoyer func([]byte), rec lecteur) resultat {
	var recus, octets atomic.Int64
	fini := make(chan struct{})
	go func() {
		defer close(fini)
		b := make([]byte, 65535)
		for {
			_ = rec.SetReadDeadline(time.Now().Add(time.Second))
			n, err := rec.Read(b)
			if err != nil {
				return // une seconde sans rien : fin du flux
			}
			if n == taillePaquet {
				recus.Add(1)
				octets.Add(int64(n))
			}
		}
	}()

	paquet := make([]byte, taillePaquet)
	parMs := mbps * 1e6 / 8 / taillePaquet / 1000
	cpu0, debut := tempsCPU(), time.Now()
	var envoyes uint64
	ticker := time.NewTicker(time.Millisecond)
	for time.Since(debut) < dureeMesure {
		<-ticker.C
		attendus := parMs * float64(time.Since(debut).Milliseconds()+1)
		for float64(envoyes) < attendus {
			binary.BigEndian.PutUint64(paquet, envoyes)
			envoyer(paquet)
			envoyes++
		}
	}
	ticker.Stop()
	<-fini
	duree := time.Since(debut) - time.Second // la dernière seconde attend la fin du flux
	cpu := tempsCPU() - cpu0

	r := resultat{
		Voie:          voie,
		DebitDemande:  mbps,
		DebitRecu:     float64(octets.Load()) * 8 / dureeMesure.Seconds() / 1e6,
		PertesPct:     100 * (1 - float64(recus.Load())/float64(envoyes)),
		CPUCoeurPct:   100 * cpu.Seconds() / duree.Seconds(),
		CPUMachinePct: 100 * cpu.Seconds() / duree.Seconds() / float64(runtime.NumCPU()),
	}
	t.Logf("%s à %.0f Mb/s : %d paquets envoyés, %d reçus, CPU %.1f %% d'un cœur", voie, mbps, envoyes, recus.Load(), r.CPUCoeurPct)
	return r
}

// --- Nœuds et serveur de coordination de test (repris des tests de tsnet) ---

func demarrerControle(t *testing.T) string {
	netns.SetEnabled(false)
	t.Cleanup(func() { netns.SetEnabled(true) })
	derpMap := integration.RunDERPAndSTUN(t, logger.Discard, "127.0.0.1")
	control := &testcontrol.Server{
		DERPMap:        derpMap,
		DNSConfig:      &tailcfg.DNSConfig{Proxied: true},
		MagicDNSDomain: "tail-scale.ts.net",
		Logf:           logger.Discard,
	}
	control.HTTPTestServer = httptest.NewUnstartedServer(control)
	control.HTTPTestServer.Start()
	t.Cleanup(control.HTTPTestServer.Close)
	return control.HTTPTestServer.URL
}

func demarrerNoeud(t *testing.T, ctx context.Context, controlURL, nom string) (*tsnet.Server, netip.Addr) {
	t.Helper()
	s := &tsnet.Server{
		Dir:        filepath.Join(t.TempDir(), nom),
		ControlURL: controlURL,
		Hostname:   nom,
		Store:      new(mem.Store),
		Ephemeral:  true,
		Logf:       logger.Discard,
	}
	t.Cleanup(func() { s.Close() })
	st, err := s.Up(ctx)
	if err != nil {
		t.Fatal(err)
	}
	return s, st.TailscaleIPs[0]
}
