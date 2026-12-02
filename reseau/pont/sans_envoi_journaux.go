//go:build !ts_omit_logtail

package main

// Sans l'étiquette ts_omit_logtail, tsnet envoie ses journaux aux serveurs de Tailscale, lien de
// connexion au compte compris (vérifié dans tailscale.com v1.106.1 : tsnet ne regarde pas
// TS_NO_LOGS_NO_SUPPORT). Ce fichier empêche donc toute compilation sans elle :
//
//	go build -tags ts_omit_logtail
//	go test -tags ts_omit_logtail
var _ = compilerAvecTsOmitLogtail
