// Package reseau : l'accès partout du compagnon, par Tailscale intégré (tsnet), comme dans l'appli
// iPhone (libs/tsbridge de moonlight-ios-bureau).
//
// Pour l'instant, seulement la mesure qui décide de ce choix (mesure_test.go) : le coût CPU du
// relais UDP par la pile réseau logicielle de Tailscale, au débit d'une session.
package reseau
