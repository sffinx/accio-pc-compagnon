package main

import (
	"context"
	"errors"
	"fmt"
	"io"
	"net"
	"net/netip"
	"sync"
	"sync/atomic"
	"time"
)

const (
	// Une session UDP sans paquet dans aucun sens depuis ce délai est fermée
	delaiInactiviteUDP = 60 * time.Second
	// Au plus ce nombre de sessions UDP par port (vidéo, audio… d'un appareil : une chacune)
	maxSessionsUDP = 64
	// Un appareil refusé n'est réexaminé qu'après ce délai (pas une vérification par paquet)
	delaiRefus = time.Minute
	// Tampons des sockets vers le moteur : une rafale vidéo de 100 Mb/s tient sans perte
	tamponUDP = 4 << 20
)

// autorise : seul un appareil du même compte que le PC (ni étiqueté, ni partagé depuis un autre
// réseau) passe, sauf si les autres comptes sont acceptés.
func (p *Pont) autorise(adresse netip.AddrPort) bool {
	if p.cfg.AutresComptes {
		return true
	}
	p.mu.Lock()
	moi := p.utilisateur
	p.mu.Unlock()
	if moi == 0 {
		return false
	}
	ctx, cancel := context.WithTimeout(p.ctx, 5*time.Second)
	defer cancel()
	qui, err := p.lc.WhoIs(ctx, adresse.String())
	if err != nil || qui.Node == nil || qui.UserProfile == nil {
		return false
	}
	return qui.UserProfile.ID == moi && !qui.Node.IsTagged()
}

func (p *Pont) cible(port int) string {
	return netip.AddrPortFrom(p.cfg.Cible, uint16(port)).String()
}

func (p *Pont) relayerTCP(ln net.Listener, port int) {
	defer ln.Close()
	for {
		c, err := ln.Accept()
		if err != nil {
			if p.ctx.Err() != nil || errors.Is(err, net.ErrClosed) {
				return
			}
			p.journal(fmt.Sprintf("TCP %d : %v", port, err))
			attendre(p.ctx, 100*time.Millisecond)
			continue
		}
		go p.connexionTCP(c, port)
	}
}

func (p *Pont) connexionTCP(c net.Conn, port int) {
	defer c.Close()
	distant, err := netip.ParseAddrPort(c.RemoteAddr().String())
	if err != nil || !p.autorise(distant) {
		p.journal(fmt.Sprintf("TCP %d : appareil d'un autre compte refusé", port))
		return
	}
	d := net.Dialer{Timeout: 5 * time.Second}
	m, err := d.DialContext(p.ctx, "tcp", p.cible(port))
	if err != nil {
		p.journal(fmt.Sprintf("TCP %d : moteur injoignable", port))
		return
	}
	defer m.Close()
	fin := make(chan struct{}, 2)
	go func() { _, _ = io.Copy(m, c); fermerEcriture(m); fin <- struct{}{} }()
	go func() { _, _ = io.Copy(c, m); fermerEcriture(c); fin <- struct{}{} }()
	select {
	case <-fin:
		<-fin
	case <-p.ctx.Done():
	}
}

func fermerEcriture(c net.Conn) {
	if cw, ok := c.(interface{ CloseWrite() error }); ok {
		_ = cw.CloseWrite()
	}
}

// ouvrirUDP ouvre les écoutes UDP sur l'adresse du nœud (une seule fois par adresse).
func (p *Pont) ouvrirUDP(ip netip.Addr) {
	p.mu.Lock()
	if p.ipUDP == ip && len(p.udp) == len(p.portsUDP) {
		p.mu.Unlock()
		return
	}
	anciens := p.udp
	p.udp, p.ipUDP = nil, ip
	p.mu.Unlock()
	for _, c := range anciens {
		c.Close()
	}
	for _, port := range p.portsUDP {
		pc, err := p.s.ListenPacket("udp", netip.AddrPortFrom(ip, uint16(port)).String())
		if err != nil {
			p.noterErreur(fmt.Errorf("écoute UDP %d : %w", port, err))
			continue
		}
		p.mu.Lock()
		p.udp = append(p.udp, pc)
		p.mu.Unlock()
		go p.relayerUDP(pc, port)
	}
}

type sessionUDP struct {
	moteur   *net.UDPConn
	activite atomic.Int64 // dernier paquet, dans un sens ou l'autre (UnixNano)
}

// relayerUDP : une socket vers le moteur par appareil (adresse et port de l'appareil), comme un
// petit NAT. Le moteur répond à l'adresse qui lui écrit : chaque flux garde la sienne.
func (p *Pont) relayerUDP(pc net.PacketConn, port int) {
	var smu sync.Mutex
	sessions := map[netip.AddrPort]*sessionUDP{}
	refus := map[netip.AddrPort]time.Time{}
	defer func() {
		pc.Close()
		smu.Lock()
		for _, s := range sessions {
			s.moteur.Close()
		}
		smu.Unlock()
	}()
	cible, err := net.ResolveUDPAddr("udp", p.cible(port))
	if err != nil {
		p.noterErreur(fmt.Errorf("UDP %d : %w", port, err))
		return
	}
	buf := make([]byte, 65535)
	for {
		n, addr, err := pc.ReadFrom(buf)
		if err != nil {
			if p.ctx.Err() != nil || errors.Is(err, net.ErrClosed) {
				return
			}
			p.journal(fmt.Sprintf("UDP %d : %v", port, err))
			attendre(p.ctx, 100*time.Millisecond)
			continue
		}
		ua, ok := addr.(*net.UDPAddr)
		if !ok {
			continue
		}
		distant := ua.AddrPort()
		smu.Lock()
		s := sessions[distant]
		nombre := len(sessions)
		smu.Unlock()
		if s == nil {
			if t, vu := refus[distant]; vu && time.Since(t) < delaiRefus {
				continue
			}
			if !p.autorise(distant) {
				if len(refus) > 1024 {
					clear(refus)
				}
				refus[distant] = time.Now()
				p.journal(fmt.Sprintf("UDP %d : appareil d'un autre compte refusé", port))
				continue
			}
			delete(refus, distant)
			if nombre >= maxSessionsUDP {
				continue
			}
			m, err := net.DialUDP("udp", nil, cible)
			if err != nil {
				p.journal(fmt.Sprintf("UDP %d : moteur injoignable", port))
				continue
			}
			_ = m.SetReadBuffer(tamponUDP)
			_ = m.SetWriteBuffer(tamponUDP)
			s = &sessionUDP{moteur: m}
			s.activite.Store(time.Now().UnixNano())
			smu.Lock()
			sessions[distant] = s
			smu.Unlock()
			go p.retourUDP(pc, addr, s, func() {
				smu.Lock()
				delete(sessions, distant)
				smu.Unlock()
			})
		}
		s.activite.Store(time.Now().UnixNano())
		_, _ = s.moteur.Write(buf[:n])
	}
}

// retourUDP : du moteur vers l'appareil, jusqu'à l'inactivité de la session
func (p *Pont) retourUDP(pc net.PacketConn, vers net.Addr, s *sessionUDP, fin func()) {
	defer func() {
		s.moteur.Close()
		fin()
	}()
	b := make([]byte, 65535)
	for {
		_ = s.moteur.SetReadDeadline(time.Now().Add(delaiInactiviteUDP))
		n, err := s.moteur.Read(b)
		if err != nil {
			var ne net.Error
			if errors.As(err, &ne) && ne.Timeout() &&
				time.Since(time.Unix(0, s.activite.Load())) < delaiInactiviteUDP {
				continue // l'appareil envoie encore (micro) : la session vit
			}
			return
		}
		s.activite.Store(time.Now().UnixNano())
		if _, err := pc.WriteTo(b[:n], vers); err != nil {
			if p.ctx.Err() != nil || errors.Is(err, net.ErrClosed) {
				return
			}
		}
	}
}
